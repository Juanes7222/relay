use axum::{
    Json, Router,
    extract::{FromRequestParts, State},
    http::{StatusCode, request::Parts},
    routing::{delete, get, post, put},
};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::{
    api::{App, Body, Ids, bearer},
    credentials::{new_token, token_hash},
    domain,
    error::{ApiError, Result},
    invitations,
};

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/auth/register", post(register))
        .route("/auth/login", post(login))
        .route("/auth/password", put(change_password))
        .route("/me", get(me))
        .route("/sessions", get(sessions))
        .route("/sessions/current", delete(logout))
        .route("/sessions/{session}", delete(revoke_session))
}

#[derive(sqlx::FromRow)]
pub(crate) struct Actor {
    pub(crate) user_id: Uuid,
    pub(crate) session_id: Uuid,
    username: String,
}

impl FromRequestParts<App> for Actor {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let digest = token_hash(bearer(&parts.headers)?).ok_or(ApiError::Unauthorized)?;
        sqlx::query_as(
            "SELECT s.user_id, s.id AS session_id, u.username
             FROM relay.sessions s JOIN relay.users u ON u.id = s.user_id
             WHERE s.token_hash = $1 AND s.expires_at > now()",
        )
        .bind(digest.as_slice())
        .fetch_optional(&app.pool)
        .await?
        .ok_or(ApiError::Unauthorized)
    }
}

#[derive(Serialize)]
struct User {
    id: Uuid,
    username: String,
}

#[derive(Serialize)]
struct Login {
    user: User,
    session: Session,
    token: String,
}

#[derive(Serialize, sqlx::FromRow)]
struct Session {
    id: Uuid,
    expires_at: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    username: String,
    password: String,
    invitation: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials {
    username: String,
    password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangePassword {
    current_password: String,
    new_password: String,
}

async fn register(
    State(app): State<App>,
    Body(input): Body<Registration>,
) -> Result<(StatusCode, Json<Login>)> {
    let username = domain::username(&input.username)?;
    domain::password(&input.password)?;
    let invitation = invitations::digest(&input.invitation)?;
    app.passwords.rate_limit("register".into())?;
    if !invitations::is_available(&app.pool, &invitation).await? {
        return Err(ApiError::Invalid("invalid_invitation"));
    }

    let hash = app.passwords.hash(input.password).await?;
    let mut tx = app.pool.begin().await?;
    let user_id = sqlx::query_scalar(
        "INSERT INTO relay.users (username, password_hash) VALUES ($1, $2) RETURNING id",
    )
    .bind(&username)
    .bind(hash)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(community_id) = invitations::redeem(&mut tx, &invitation, user_id, false).await? {
        invitations::add_member(&mut tx, community_id, user_id).await?;
    }
    let response = start_session(
        &mut tx,
        User {
            id: user_id,
            username,
        },
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(response)))
}

async fn login(State(app): State<App>, Body(input): Body<Credentials>) -> Result<Json<Login>> {
    let username = domain::username(&input.username).map_err(|_| ApiError::Unauthorized)?;
    if input.password.is_empty() || input.password.len() > 1024 {
        return Err(ApiError::Unauthorized);
    }
    app.passwords.rate_limit(format!("login/{username}"))?;
    let user: Option<(Uuid, String)> =
        sqlx::query_as("SELECT id, password_hash FROM relay.users WHERE username = $1")
            .bind(&username)
            .fetch_optional(&app.pool)
            .await?;
    let hash = user
        .as_ref()
        .map_or(&app.passwords.dummy_hash, |(_, hash)| hash);
    if !app.passwords.verify(input.password, hash.clone()).await? {
        return Err(ApiError::Unauthorized);
    }
    let (id, hash) = user.ok_or(ApiError::Unauthorized)?;
    let mut tx = app.pool.begin().await?;
    lock_password(&mut tx, id, &hash).await?;
    let session = start_session(&mut tx, User { id, username }).await?;
    tx.commit().await?;
    Ok(Json(session))
}

async fn lock_password(connection: &mut PgConnection, user: Uuid, expected: &str) -> Result<()> {
    let current: String =
        sqlx::query_scalar("SELECT password_hash FROM relay.users WHERE id = $1 FOR NO KEY UPDATE")
            .bind(user)
            .fetch_one(connection)
            .await?;
    if current != expected {
        return Err(ApiError::Unauthorized);
    }
    Ok(())
}

async fn start_session(connection: &mut PgConnection, user: User) -> Result<Login> {
    let (token, digest) = new_token()?;
    let session = sqlx::query_as(
        "INSERT INTO relay.sessions (user_id, token_hash, expires_at)
         SELECT $1, $2, now() + interval '30 days'
         WHERE (SELECT count(*) FROM relay.sessions WHERE user_id = $1 AND expires_at > now()) < 20
         RETURNING id, floor(extract(epoch FROM expires_at))::bigint AS expires_at",
    )
    .bind(user.id)
    .bind(digest.as_slice())
    .fetch_optional(connection)
    .await?
    .ok_or(ApiError::Conflict("session_limit"))?;
    Ok(Login {
        user,
        session,
        token,
    })
}

async fn change_password(
    State(app): State<App>,
    actor: Actor,
    Body(input): Body<ChangePassword>,
) -> Result<StatusCode> {
    domain::password(&input.new_password)?;
    if input.current_password.is_empty() || input.current_password.len() > 1024 {
        return Err(ApiError::Unauthorized);
    }
    app.passwords
        .rate_limit(format!("password/{}", actor.user_id))?;
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM relay.users WHERE id = $1")
        .bind(actor.user_id)
        .fetch_one(&app.pool)
        .await?;
    if !app
        .passwords
        .verify(input.current_password, hash.clone())
        .await?
    {
        return Err(ApiError::Unauthorized);
    }
    let updated = app.passwords.hash(input.new_password).await?;
    let mut tx = app.pool.begin().await?;
    lock_password(&mut tx, actor.user_id, &hash).await?;
    let current: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM relay.sessions WHERE id = $1 AND expires_at > now() FOR UPDATE",
    )
    .bind(actor.session_id)
    .fetch_optional(&mut *tx)
    .await?;
    if current.is_none() {
        return Err(ApiError::Unauthorized);
    }

    sqlx::query("UPDATE relay.users SET password_hash = $2 WHERE id = $1")
        .bind(actor.user_id)
        .bind(updated)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM relay.sessions WHERE user_id = $1")
        .bind(actor.user_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn me(actor: Actor) -> Json<User> {
    Json(User {
        id: actor.user_id,
        username: actor.username,
    })
}

#[derive(Serialize)]
struct SessionList {
    current: Uuid,
    sessions: Vec<Session>,
}

async fn sessions(State(app): State<App>, actor: Actor) -> Result<Json<SessionList>> {
    let sessions = sqlx::query_as(
        "SELECT id, floor(extract(epoch FROM expires_at))::bigint AS expires_at
         FROM relay.sessions WHERE user_id = $1 AND expires_at > now() ORDER BY created_at, id",
    )
    .bind(actor.user_id)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(SessionList {
        current: actor.session_id,
        sessions,
    }))
}

async fn logout(State(app): State<App>, actor: Actor) -> Result<StatusCode> {
    delete_session(&app.pool, actor.user_id, actor.session_id).await
}

async fn revoke_session(
    State(app): State<App>,
    actor: Actor,
    Ids(session_id): Ids<Uuid>,
) -> Result<StatusCode> {
    delete_session(&app.pool, actor.user_id, session_id).await
}

async fn delete_session(pool: &PgPool, user_id: Uuid, session_id: Uuid) -> Result<StatusCode> {
    let result = sqlx::query("DELETE FROM relay.sessions WHERE id = $1 AND user_id = $2")
        .bind(session_id)
        .bind(user_id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}
