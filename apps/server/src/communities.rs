use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, put},
};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{
    api::{App, Body, Cursor, Ids, Page},
    domain::{self, ChannelKind, Role},
    error::{ApiError, Result},
    identity::Actor,
};

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/communities", get(list).post(create))
        .route("/communities/{community}", get(details).put(rename))
        .route("/communities/{community}/members", get(members))
        .route(
            "/communities/{community}/members/{user}",
            put(set_role).delete(remove_member),
        )
        .route(
            "/communities/{community}/channels",
            get(channels).post(create_channel),
        )
        .route(
            "/communities/{community}/channels/{channel}",
            get(channel).put(update_channel).delete(delete_channel),
        )
        .merge(crate::invitations::routes())
}

#[derive(Serialize, sqlx::FromRow)]
pub(crate) struct Community {
    id: Uuid,
    name: String,
    role: Role,
    is_public: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    picture_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    banner_id: Option<Uuid>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Member {
    user_id: Uuid,
    username: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    picture_id: Option<Uuid>,
    role: Role,
}

#[derive(Serialize, sqlx::FromRow)]
struct Channel {
    id: Uuid,
    community_id: Uuid,
    name: String,
    kind: ChannelKind,
    minimum_role: Role,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Name {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewRole {
    role: Role,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewChannel {
    name: String,
    kind: ChannelKind,
    minimum_role: Role,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChannelSettings {
    name: String,
    minimum_role: Role,
}

async fn list(
    State(app): State<App>,
    actor: Actor,
    cursor: Cursor,
) -> Result<Json<Page<Community>>> {
    let communities = sqlx::query_as(
        "SELECT c.id, c.name, m.role, c.is_public, c.description, c.picture_id, c.banner_id FROM relay.memberships m
         JOIN relay.communities c ON c.id = m.community_id
         WHERE m.user_id = $1 AND NOT c.direct AND ($2::uuid IS NULL OR c.id > $2) ORDER BY c.id LIMIT 51",
    )
    .bind(actor.user_id)
    .bind(cursor.after())
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(Page::new(communities, |item: &Community| item.id)))
}

async fn create(
    State(app): State<App>,
    actor: Actor,
    Body(input): Body<Name>,
) -> Result<(StatusCode, Json<Community>)> {
    let name = domain::name(&input.name)?;
    let mut tx = app.pool.begin().await?;
    let id = sqlx::query_scalar("INSERT INTO relay.communities (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO relay.memberships (community_id, user_id, role) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(actor.user_id)
        .bind(Role::Owner)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(Community {
            id,
            name: name.into(),
            role: Role::Owner,
            is_public: false,
            description: None,
            picture_id: None,
            banner_id: None,
        }),
    ))
}

async fn details(
    State(app): State<App>,
    actor: Actor,
    Ids(community): Ids<Uuid>,
) -> Result<Json<Community>> {
    let community = sqlx::query_as(
        "SELECT c.id, c.name, m.role, c.is_public, c.description, c.picture_id, c.banner_id FROM relay.communities c
         JOIN relay.memberships m ON m.community_id = c.id WHERE c.id = $1 AND m.user_id = $2 AND NOT c.direct",
    )
    .bind(community)
    .bind(actor.user_id)
    .fetch_optional(&app.pool)
    .await?
    .ok_or(ApiError::NotFound)?;
    Ok(Json(community))
}

async fn rename(
    State(app): State<App>,
    actor: Actor,
    Ids(community): Ids<Uuid>,
    Body(input): Body<Name>,
) -> Result<Json<Community>> {
    let name = domain::name(&input.name)?;
    let mut tx = app.pool.begin().await?;
    let role = lock_role(&mut tx, community, actor.user_id).await?;
    role.require_manager()?;
    let (is_public, description, picture_id, banner_id) = sqlx::query_as(
        "UPDATE relay.communities SET name = $2 WHERE id = $1 RETURNING is_public, description, picture_id, banner_id",
    )
    .bind(community)
    .bind(name)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(Community {
        id: community,
        name: name.into(),
        role,
        is_public,
        description,
        picture_id,
        banner_id,
    }))
}

/// Serialize permission checks with administrative changes in the same community.
pub(crate) async fn lock_role(
    connection: &mut PgConnection,
    community: Uuid,
    user: Uuid,
) -> Result<Role> {
    // Only a member can take the write lock. Recheck their role after any wait.
    sqlx::query(
        "SELECT c.id FROM relay.communities c
                 JOIN relay.memberships m ON m.community_id = c.id
                 WHERE c.id = $1 AND m.user_id = $2 AND NOT c.direct FOR NO KEY UPDATE OF c",
    )
    .bind(community)
    .bind(user)
    .fetch_optional(&mut *connection)
    .await?
    .ok_or(ApiError::NotFound)?;
    role(connection, community, user).await
}

// Concurrent readers only need to protect their own permission and session
// through the page read. Administrative writes still serialize on the community.
pub(crate) async fn read_role(
    connection: &mut PgConnection,
    community: Uuid,
    actor: &Actor,
) -> Result<Role> {
    sqlx::query_scalar(
        "SELECT m.role FROM relay.memberships m
         JOIN relay.communities c ON c.id = m.community_id AND NOT c.direct
         JOIN relay.sessions s ON s.user_id = m.user_id
         WHERE m.community_id = $1 AND m.user_id = $2 AND s.id = $3
           AND s.expires_at > clock_timestamp() FOR SHARE OF m, s",
    )
    .bind(community)
    .bind(actor.user_id)
    .bind(actor.session_id)
    .fetch_optional(connection)
    .await?
    .ok_or(ApiError::NotFound)
}

async fn role(connection: &mut PgConnection, community: Uuid, user: Uuid) -> Result<Role> {
    sqlx::query_scalar(
        "SELECT role FROM relay.memberships WHERE community_id = $1 AND user_id = $2",
    )
    .bind(community)
    .bind(user)
    .fetch_optional(connection)
    .await?
    .ok_or(ApiError::NotFound)
}

async fn members(
    State(app): State<App>,
    actor: Actor,
    Ids(community): Ids<Uuid>,
    cursor: Cursor,
) -> Result<Json<Page<Member>>> {
    let mut tx = app.pool.begin().await?;
    read_role(&mut tx, community, &actor).await?;
    let members = sqlx::query_as(
        "SELECT u.id AS user_id, u.username, u.display_name, u.picture_id, m.role FROM relay.memberships m
         JOIN relay.users u ON u.id = m.user_id WHERE m.community_id = $1
         AND ($2::uuid IS NULL OR u.id > $2) ORDER BY u.id LIMIT 51",
    )
    .bind(community)
    .bind(cursor.after())
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(Page::new(members, |item: &Member| item.user_id)))
}

async fn set_role(
    State(app): State<App>,
    actor: Actor,
    Ids((community, user)): Ids<(Uuid, Uuid)>,
    Body(input): Body<NewRole>,
) -> Result<StatusCode> {
    let mut tx = app.pool.begin().await?;
    lock_role(&mut tx, community, actor.user_id)
        .await?
        .require_owner()?;
    let previous = role(&mut tx, community, user).await?;
    if input.role == Role::Owner || previous == Role::Owner {
        return Err(ApiError::Forbidden);
    }
    sqlx::query("UPDATE relay.memberships SET role = $3 WHERE community_id = $1 AND user_id = $2")
        .bind(community)
        .bind(user)
        .bind(input.role)
        .execute(&mut *tx)
        .await?;
    if previous > input.role {
        revoke_member_invites(&mut tx, community, user).await?;
        sqlx::query(
            "DELETE FROM relay.voice_grants g USING relay.channels c
             WHERE g.channel_id = c.id AND g.community_id = $1 AND g.user_id = $2 AND c.minimum_role > $3",
        ).bind(community).bind(user).bind(input.role).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_member(
    State(app): State<App>,
    actor: Actor,
    Ids((community, user)): Ids<(Uuid, Uuid)>,
) -> Result<StatusCode> {
    let mut tx = app.pool.begin().await?;
    let requester = lock_role(&mut tx, community, actor.user_id).await?;
    if actor.user_id != user {
        requester.require_manager()?;
    }
    let target = role(&mut tx, community, user).await?;
    let allowed = requester.may_remove(target) || (actor.user_id == user && target != Role::Owner);
    if !allowed {
        return Err(ApiError::Forbidden);
    }
    revoke_member_invites(&mut tx, community, user).await?;
    sqlx::query("DELETE FROM relay.memberships WHERE community_id = $1 AND user_id = $2")
        .bind(community)
        .bind(user)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn revoke_member_invites(
    connection: &mut PgConnection,
    community: Uuid,
    user: Uuid,
) -> Result<()> {
    sqlx::query(
        "UPDATE relay.invitations SET revoked_at = clock_timestamp()
         WHERE community_id = $1 AND created_by = $2 AND redeemed_at IS NULL AND revoked_at IS NULL
           AND expires_at > clock_timestamp()",
    )
    .bind(community)
    .bind(user)
    .execute(connection)
    .await?;
    Ok(())
}

async fn channels(
    State(app): State<App>,
    actor: Actor,
    Ids(community): Ids<Uuid>,
    cursor: Cursor,
) -> Result<Json<Page<Channel>>> {
    let mut tx = app.pool.begin().await?;
    let role = read_role(&mut tx, community, &actor).await?;
    let channels = sqlx::query_as(
        "SELECT id, community_id, name, kind, minimum_role FROM relay.channels
         WHERE community_id = $1 AND minimum_role <= $2 AND ($3::uuid IS NULL OR id > $3)
         ORDER BY id LIMIT 51",
    )
    .bind(community)
    .bind(role)
    .bind(cursor.after())
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(Page::new(channels, |item: &Channel| item.id)))
}

async fn channel(
    State(app): State<App>,
    actor: Actor,
    Ids((community, channel)): Ids<(Uuid, Uuid)>,
) -> Result<Json<Channel>> {
    let mut tx = app.pool.begin().await?;
    let role = read_role(&mut tx, community, &actor).await?;
    let channel = find_channel(&mut tx, community, channel, role).await?;
    tx.commit().await?;
    Ok(Json(channel))
}

async fn find_channel(
    connection: &mut PgConnection,
    community: Uuid,
    channel: Uuid,
    role: Role,
) -> Result<Channel> {
    sqlx::query_as(
        "SELECT id, community_id, name, kind, minimum_role FROM relay.channels
         WHERE community_id = $1 AND id = $2 AND minimum_role <= $3",
    )
    .bind(community)
    .bind(channel)
    .bind(role)
    .fetch_optional(connection)
    .await?
    .ok_or(ApiError::NotFound)
}

async fn create_channel(
    State(app): State<App>,
    actor: Actor,
    Ids(community): Ids<Uuid>,
    Body(input): Body<NewChannel>,
) -> Result<(StatusCode, Json<Channel>)> {
    let mut tx = app.pool.begin().await?;
    let role = lock_role(&mut tx, community, actor.user_id).await?;
    role.require_manager()?;
    if role < input.minimum_role {
        return Err(ApiError::Forbidden);
    }
    let channel = sqlx::query_as(
        "INSERT INTO relay.channels (community_id, name, kind, minimum_role)
         VALUES ($1, $2, $3, $4) RETURNING id, community_id, name, kind, minimum_role",
    )
    .bind(community)
    .bind(domain::name(&input.name)?)
    .bind(input.kind)
    .bind(input.minimum_role)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(channel)))
}

async fn update_channel(
    State(app): State<App>,
    actor: Actor,
    Ids((community, channel)): Ids<(Uuid, Uuid)>,
    Body(input): Body<ChannelSettings>,
) -> Result<Json<Channel>> {
    let mut tx = app.pool.begin().await?;
    let role = lock_role(&mut tx, community, actor.user_id).await?;
    role.require_manager()?;
    let before = find_channel(&mut tx, community, channel, role).await?;
    if role < input.minimum_role {
        return Err(ApiError::Forbidden);
    }
    let channel = sqlx::query_as(
        "UPDATE relay.channels SET name = $2, minimum_role = $3 WHERE id = $1
         RETURNING id, community_id, name, kind, minimum_role",
    )
    .bind(before.id)
    .bind(domain::name(&input.name)?)
    .bind(input.minimum_role)
    .fetch_one(&mut *tx)
    .await?;
    if before.minimum_role < input.minimum_role {
        sqlx::query(
            "DELETE FROM relay.voice_grants g USING relay.memberships m
             WHERE g.channel_id = $1 AND (m.community_id, m.user_id) = (g.community_id, g.user_id)
                 AND m.role < $2",
        )
        .bind(before.id)
        .bind(input.minimum_role)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Json(channel))
}

async fn delete_channel(
    State(app): State<App>,
    actor: Actor,
    Ids((community, channel)): Ids<(Uuid, Uuid)>,
) -> Result<StatusCode> {
    let mut tx = app.pool.begin().await?;
    let role = lock_role(&mut tx, community, actor.user_id).await?;
    role.require_manager()?;
    let channel = find_channel(&mut tx, community, channel, role).await?;
    sqlx::query("DELETE FROM relay.channels WHERE id = $1")
        .bind(channel.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
