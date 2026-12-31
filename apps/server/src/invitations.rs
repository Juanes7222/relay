use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::{
    api::{App, Body, Cursor, Ids, Page},
    communities::{lock_role, read_role},
    credentials::{new_token, token_hash},
    domain::Role,
    error::{ApiError, Result},
    identity::Actor,
};

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/communities/{community}/invitations",
            get(list).post(create),
        )
        .route(
            "/communities/{community}/invitations/{invitation}",
            delete(revoke),
        )
        .route("/invitations/redeem", post(join))
}

#[derive(Serialize, sqlx::FromRow)]
struct Invitation {
    id: Uuid,
    expires_at: i64,
    status: String,
}

#[derive(Serialize)]
pub(crate) struct IssuedInvitation {
    #[serde(flatten)]
    invitation: Invitation,
    token: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Redemption {
    token: String,
}

#[derive(Serialize)]
struct Membership {
    community_id: Uuid,
    role: Role,
}

pub(crate) fn digest(token: &str) -> Result<[u8; 32]> {
    token_hash(token).ok_or(ApiError::Invalid("invalid_invitation"))
}

pub(crate) async fn is_available(pool: &PgPool, digest: &[u8; 32]) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM relay.invitations WHERE token_hash = $1
         AND expires_at > now() AND redeemed_at IS NULL AND revoked_at IS NULL)",
    )
    .bind(digest.as_slice())
    .fetch_one(pool)
    .await?)
}

pub(crate) async fn redeem(
    connection: &mut PgConnection,
    digest: &[u8; 32],
    user: Uuid,
    community_only: bool,
) -> Result<Option<Uuid>> {
    sqlx::query_scalar(
        "UPDATE relay.invitations SET redeemed_at = clock_timestamp(), redeemed_by = $2
         WHERE token_hash = $1 AND expires_at > clock_timestamp() AND redeemed_at IS NULL AND revoked_at IS NULL
           AND (NOT $3 OR community_id IS NOT NULL)
         RETURNING community_id",
    ).bind(digest.as_slice()).bind(user).bind(community_only).fetch_optional(connection).await?
        .ok_or(ApiError::Invalid("invalid_invitation"))
}

pub(crate) async fn add_member(
    connection: &mut PgConnection,
    community: Uuid,
    user: Uuid,
) -> Result<()> {
    sqlx::query("INSERT INTO relay.memberships (community_id, user_id, role) VALUES ($1, $2, $3)")
        .bind(community)
        .bind(user)
        .bind(Role::Member)
        .execute(connection)
        .await?;
    Ok(())
}

pub(crate) async fn issue(
    connection: &mut PgConnection,
    community: Option<Uuid>,
    creator: Option<Uuid>,
) -> Result<IssuedInvitation> {
    let (token, hash) = new_token()?;
    let invitation = sqlx::query_as(
        "INSERT INTO relay.invitations (community_id, created_by, token_hash, expires_at)
         SELECT $1, $2, $3, now() + interval '24 hours'
         WHERE $1 IS NULL OR (SELECT count(*) FROM relay.invitations WHERE community_id = $1
            AND revoked_at IS NULL AND redeemed_at IS NULL AND expires_at > now()) < 64
         RETURNING id, floor(extract(epoch FROM expires_at))::bigint AS expires_at, 'active' AS status",
    ).bind(community).bind(creator).bind(hash.as_slice()).fetch_optional(connection).await?
        .ok_or(ApiError::Conflict("invitation_limit"))?;
    Ok(IssuedInvitation { invitation, token })
}

async fn create(
    State(app): State<App>,
    actor: Actor,
    Ids(community): Ids<Uuid>,
) -> Result<(StatusCode, Json<IssuedInvitation>)> {
    let mut tx = app.pool.begin().await?;
    lock_role(&mut tx, community, actor.user_id)
        .await?
        .require_manager()?;
    let is_public: bool =
        sqlx::query_scalar("SELECT is_public FROM relay.communities WHERE id = $1")
            .bind(community)
            .fetch_one(&mut *tx)
            .await?;
    if is_public {
        return Err(ApiError::Conflict("community_is_public"));
    }
    let invitation = issue(&mut tx, Some(community), Some(actor.user_id)).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(invitation)))
}

async fn list(
    State(app): State<App>,
    actor: Actor,
    Ids(community): Ids<Uuid>,
    cursor: Cursor,
) -> Result<Json<Page<Invitation>>> {
    let mut tx = app.pool.begin().await?;
    read_role(&mut tx, community, &actor)
        .await?
        .require_manager()?;
    let invitations = sqlx::query_as(
        "SELECT id, floor(extract(epoch FROM expires_at))::bigint AS expires_at,
         CASE WHEN redeemed_at IS NOT NULL THEN 'redeemed'
              WHEN revoked_at IS NOT NULL THEN 'revoked'
              WHEN expires_at <= now() THEN 'expired' ELSE 'active' END AS status
         FROM relay.invitations WHERE community_id = $1 AND ($2::uuid IS NULL OR id > $2) ORDER BY id LIMIT 51",
    ).bind(community).bind(cursor.after()).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(Page::new(invitations, |item: &Invitation| item.id)))
}

async fn revoke(
    State(app): State<App>,
    actor: Actor,
    Ids((community, invitation)): Ids<(Uuid, Uuid)>,
) -> Result<StatusCode> {
    let mut tx = app.pool.begin().await?;
    lock_role(&mut tx, community, actor.user_id)
        .await?
        .require_manager()?;
    let result = sqlx::query(
        "UPDATE relay.invitations SET revoked_at = clock_timestamp()
         WHERE id = $1 AND community_id = $2 AND redeemed_at IS NULL AND revoked_at IS NULL
           AND expires_at > clock_timestamp()",
    )
    .bind(invitation)
    .bind(community)
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn join(
    State(app): State<App>,
    actor: Actor,
    Body(input): Body<Redemption>,
) -> Result<Json<Membership>> {
    let hash = digest(&input.token)?;
    let mut tx = app.pool.begin().await?;
    let community_id = redeem(&mut tx, &hash, actor.user_id, true)
        .await?
        .ok_or(ApiError::Invalid("invalid_invitation"))?;
    add_member(&mut tx, community_id, actor.user_id).await?;
    tx.commit().await?;
    Ok(Json(Membership {
        community_id,
        role: Role::Member,
    }))
}
