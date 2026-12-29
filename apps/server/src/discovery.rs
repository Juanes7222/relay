use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    api::{App, Body, Cursor, Ids, Page},
    communities::lock_role,
    domain::{self, Role},
    error::{ApiError, Result},
    identity::{Actor, User},
};

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/directory/users", get(find_user))
        .route("/directory/communities", get(find_communities))
        .route("/communities/{community}/join", post(join_community))
        .route(
            "/communities/{community}/visibility",
            axum::routing::put(set_visibility),
        )
        .route("/friends", get(friends))
        .route(
            "/friends/{user}",
            post(request_friend)
                .put(accept_friend)
                .delete(remove_friend),
        )
}

#[derive(Deserialize)]
struct Search {
    q: String,
    after: Option<Uuid>,
}

async fn find_user(
    State(app): State<App>,
    actor: Actor,
    Query(search): Query<Search>,
) -> Result<Json<Option<User>>> {
    let username = domain::username(search.q.trim())?;
    app.discovery_attempts.check(actor.user_id.to_string())?;
    let user =
        sqlx::query_as("SELECT id, username FROM relay.users WHERE username = $1 AND id <> $2")
            .bind(username)
            .bind(actor.user_id)
            .fetch_optional(&app.pool)
            .await?;
    Ok(Json(user))
}

#[derive(Serialize, sqlx::FromRow)]
struct PublicCommunity {
    id: Uuid,
    name: String,
    joined: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    picture_id: Option<Uuid>,
}

async fn find_communities(
    State(app): State<App>,
    actor: Actor,
    Query(search): Query<Search>,
) -> Result<Json<Page<PublicCommunity>>> {
    let name = domain::name(&search.q)?;
    app.discovery_attempts.check(actor.user_id.to_string())?;
    let communities = sqlx::query_as(
        "SELECT c.id, c.name, c.description, c.picture_id, (m.user_id IS NOT NULL) AS joined
         FROM relay.communities c LEFT JOIN relay.memberships m ON m.community_id = c.id AND m.user_id = $1
         WHERE c.is_public AND strpos(lower(c.name), lower($2)) > 0
           AND ($3::uuid IS NULL OR c.id > $3) ORDER BY c.id LIMIT 51",
    )
    .bind(actor.user_id)
    .bind(name)
    .bind(search.after)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(Page::new(communities, |entry: &PublicCommunity| {
        entry.id
    })))
}

async fn join_community(
    State(app): State<App>,
    actor: Actor,
    Ids(community): Ids<Uuid>,
) -> Result<StatusCode> {
    app.discovery_attempts.check(actor.user_id.to_string())?;
    let mut tx = app.pool.begin().await?;
    let open: bool = sqlx::query_scalar(
        "SELECT is_public FROM relay.communities WHERE id = $1 AND is_public FOR NO KEY UPDATE",
    )
    .bind(community)
    .fetch_optional(&mut *tx)
    .await?
    .unwrap_or(false);
    if !open {
        return Err(ApiError::NotFound);
    }
    sqlx::query(
        "INSERT INTO relay.memberships (community_id, user_id, role) VALUES ($1, $2, $3)
         ON CONFLICT (community_id, user_id) DO NOTHING",
    )
    .bind(community)
    .bind(actor.user_id)
    .bind(Role::Member)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Visibility {
    is_public: bool,
}

async fn set_visibility(
    State(app): State<App>,
    actor: Actor,
    Ids(community): Ids<Uuid>,
    Body(input): Body<Visibility>,
) -> Result<StatusCode> {
    let mut tx = app.pool.begin().await?;
    lock_role(&mut tx, community, actor.user_id)
        .await?
        .require_owner()?;
    sqlx::query("UPDATE relay.communities SET is_public = $2 WHERE id = $1")
        .bind(community)
        .bind(input.is_public)
        .execute(&mut *tx)
        .await?;
    if input.is_public {
        sqlx::query(
            "UPDATE relay.invitations SET revoked_at = clock_timestamp() WHERE community_id = $1
             AND redeemed_at IS NULL AND revoked_at IS NULL AND expires_at > clock_timestamp()",
        )
        .bind(community)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, sqlx::FromRow)]
struct Friend {
    id: Uuid,
    username: String,
    incoming: bool,
    accepted: bool,
}

async fn friends(
    State(app): State<App>,
    actor: Actor,
    cursor: Cursor,
) -> Result<Json<Page<Friend>>> {
    let entries = sqlx::query_as(
        "SELECT u.id, u.username, f.requester <> $1 AS incoming, f.accepted
         FROM relay.friendships f JOIN relay.users u ON u.id = CASE
           WHEN f.lower_user = $1 THEN f.upper_user ELSE f.lower_user END
         WHERE (f.lower_user = $1 OR f.upper_user = $1) AND ($2::uuid IS NULL OR u.id > $2)
         ORDER BY u.id LIMIT 51",
    )
    .bind(actor.user_id)
    .bind(cursor.after())
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(Page::new(entries, |friend: &Friend| friend.id)))
}

async fn request_friend(
    State(app): State<App>,
    actor: Actor,
    Ids(user): Ids<Uuid>,
) -> Result<StatusCode> {
    let requester = actor.user_id;
    app.discovery_attempts.check(requester.to_string())?;
    if requester == user {
        return Err(ApiError::Invalid("cannot_add_yourself"));
    }
    sqlx::query(
        "INSERT INTO relay.friendships (lower_user, upper_user, requester)
         SELECT LEAST($1::uuid, id), GREATEST($1::uuid, id), $1 FROM relay.users WHERE id = $2
         ON CONFLICT (lower_user, upper_user) DO NOTHING",
    )
    .bind(requester)
    .bind(user)
    .execute(&app.pool)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn accept_friend(
    State(app): State<App>,
    actor: Actor,
    Ids(user): Ids<Uuid>,
) -> Result<StatusCode> {
    let changed = sqlx::query(
        "UPDATE relay.friendships SET accepted = true
         WHERE lower_user = LEAST($1::uuid, $2::uuid) AND upper_user = GREATEST($1, $2)
           AND requester = $2",
    )
    .bind(actor.user_id)
    .bind(user)
    .execute(&app.pool)
    .await?;
    if changed.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_friend(
    State(app): State<App>,
    actor: Actor,
    Ids(user): Ids<Uuid>,
) -> Result<StatusCode> {
    sqlx::query(
        "DELETE FROM relay.friendships WHERE lower_user = LEAST($1::uuid, $2::uuid)
         AND upper_user = GREATEST($1, $2)",
    )
    .bind(actor.user_id)
    .bind(user)
    .execute(&app.pool)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
