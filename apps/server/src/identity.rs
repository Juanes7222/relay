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
        .route("/auth/password/verify", post(verify_password))
        .route("/me", get(me))
        .route("/sessions", get(sessions))
        .route("/sessions/current", delete(logout))
        .route("/sessions/{session}", delete(revoke_session))
}

#[derive(sqlx::FromRow)]
pub(crate) struct Actor {
    pub(crate) user_id: Uuid,
    pub(crate) session_id: Uuid,
}

impl FromRequestParts<App> for Actor {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let digest = token_hash(bearer(&parts.headers)?).ok_or(ApiError::Unauthorized)?;
        sqlx::query_as(
            "SELECT s.user_id, s.id AS session_id
             FROM relay.sessions s
             WHERE s.token_hash = $1 AND s.expires_at > now()",
        )
        .bind(digest.as_slice())
        .fetch_optional(&app.pool)
        .await?
        .ok_or(ApiError::Unauthorized)
    }
}

#[derive(Serialize, sqlx::FromRow)]
pub(crate) struct User {
    pub(crate) id: Uuid,
    pub(crate) username: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[sqlx(default)]
    display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[sqlx(default)]
    picture_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[sqlx(default)]
    banner_id: Option<Uuid>,
}

#[derive(Serialize)]
pub(crate) struct Login {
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
    if !app.legacy_registration {
        return Err(ApiError::Rejected(
            StatusCode::FORBIDDEN,
            "password_registration_disabled",
        ));
    }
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
    let response = start_session(&mut tx, user_id).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(response)))
}

async fn login(State(app): State<App>, Body(input): Body<Credentials>) -> Result<Json<Login>> {
    let username = domain::username(&input.username).map_err(|_| ApiError::Unauthorized)?;
    if input.password.is_empty() || input.password.len() > 1024 {
        return Err(ApiError::Unauthorized);
    }
    app.passwords.rate_limit(format!("login/{username}"))?;
    let user: Option<(Uuid, Option<String>)> =
        sqlx::query_as("SELECT id, password_hash FROM relay.users WHERE username = $1")
            .bind(&username)
            .fetch_optional(&app.pool)
            .await?;
    let hash = user
        .as_ref()
        .and_then(|(_, hash)| hash.as_ref())
        .unwrap_or(&app.passwords.dummy_hash);
    if !app.passwords.verify(input.password, hash.clone()).await? {
        return Err(ApiError::Unauthorized);
    }
    let (id, Some(hash)) = user.ok_or(ApiError::Unauthorized)? else {
        return Err(ApiError::Unauthorized);
    };
    let mut tx = app.pool.begin().await?;
    lock_password(&mut tx, id, &hash).await?;
    let session = start_session(&mut tx, id).await?;
    if session.user.username != username {
        return Err(ApiError::Unauthorized);
    }
    tx.commit().await?;
    Ok(Json(session))
}

async fn lock_password(connection: &mut PgConnection, user: Uuid, expected: &str) -> Result<()> {
    let current: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM relay.users WHERE id = $1 FOR NO KEY UPDATE")
            .bind(user)
            .fetch_one(connection)
            .await?;
    if current.as_deref() != Some(expected) {
        return Err(ApiError::Unauthorized);
    }
    Ok(())
}

pub(crate) async fn start_session(connection: &mut PgConnection, id: Uuid) -> Result<Login> {
    let user = load_user(connection, id).await?;
    let (token, digest) = new_token()?;
    let session = sqlx::query_as(
        "INSERT INTO relay.sessions (user_id, token_hash, expires_at, identity_verified_at)
         SELECT $1, $2, now() + interval '30 days', now()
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
    let hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM relay.users WHERE id = $1")
            .bind(actor.user_id)
            .fetch_one(&app.pool)
            .await?;
    let hash = hash.ok_or(ApiError::Unauthorized)?;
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordProof {
    password: String,
}

async fn verify_password(
    State(app): State<App>,
    actor: Actor,
    Body(input): Body<PasswordProof>,
) -> Result<StatusCode> {
    if input.password.is_empty() || input.password.len() > 1024 {
        return Err(ApiError::Invalid("password_rejected"));
    }
    app.passwords
        .rate_limit(format!("password/{}", actor.user_id))?;
    let hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM relay.users WHERE id = $1")
            .bind(actor.user_id)
            .fetch_one(&app.pool)
            .await?;
    let hash = hash.ok_or(ApiError::Invalid("password_rejected"))?;
    if !app.passwords.verify(input.password, hash.clone()).await? {
        return Err(ApiError::Invalid("password_rejected"));
    }
    let mut tx = app.pool.begin().await?;
    lock_password(&mut tx, actor.user_id, &hash).await?;
    confirm_session(&mut tx, actor.user_id, actor.session_id, false).await?;
    mark_verified(&mut tx, actor.session_id).await?;
    tx.commit().await?;
    tracing::info!(user = %actor.user_id, "Relay account verified by password");
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn confirm_session(
    connection: &mut PgConnection,
    user: Uuid,
    session: Uuid,
    recent: bool,
) -> Result<()> {
    let fresh = sqlx::query_scalar::<_, bool>(
        "SELECT COALESCE(identity_verified_at > clock_timestamp() - interval '5 minutes', false)
         FROM relay.sessions WHERE id = $1 AND user_id = $2 AND expires_at > clock_timestamp()
         FOR UPDATE",
    )
    .bind(session)
    .bind(user)
    .fetch_optional(connection)
    .await?
    .ok_or(ApiError::Unauthorized)?;
    if recent && !fresh {
        return Err(ApiError::Conflict("verification_required"));
    }
    Ok(())
}

pub(crate) async fn mark_verified(connection: &mut PgConnection, session: Uuid) -> Result<()> {
    sqlx::query("UPDATE relay.sessions SET identity_verified_at = clock_timestamp() WHERE id = $1")
        .bind(session)
        .execute(connection)
        .await?;
    Ok(())
}

async fn load_user(connection: &mut PgConnection, id: Uuid) -> Result<User> {
    Ok(sqlx::query_as(
        "SELECT id, username, display_name, picture_id, banner_id FROM relay.users WHERE id = $1",
    )
    .bind(id)
    .fetch_one(connection)
    .await?)
}

async fn me(State(app): State<App>, actor: Actor) -> Result<Json<User>> {
    let mut connection = app.pool.acquire().await?;
    Ok(Json(load_user(&mut connection, actor.user_id).await?))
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
