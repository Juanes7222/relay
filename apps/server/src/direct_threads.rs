use axum::{
    Json, Router,
    extract::State,
    routing::{get, post},
};
use relay_protocol::control::DirectThread;
use uuid::Uuid;

use crate::{
    api::{App, Cursor, Ids, Page},
    error::{ApiError, Result},
    identity::Actor,
};

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/direct-threads", get(list))
        .route("/direct-threads/{peer}", post(open))
}

#[derive(sqlx::FromRow)]
struct Thread {
    id: Uuid,
    community_id: Uuid,
    peer_id: Uuid,
    username: String,
}

impl From<Thread> for DirectThread {
    fn from(row: Thread) -> Self {
        Self {
            id: row.id,
            community_id: row.community_id,
            peer_id: row.peer_id,
            username: row.username,
        }
    }
}

async fn list(
    State(app): State<App>,
    actor: Actor,
    cursor: Cursor,
) -> Result<Json<Page<DirectThread>>> {
    let threads = sqlx::query_as::<_, Thread>(
        "SELECT t.channel_id AS id, t.community_id, peer.id AS peer_id, peer.username
         FROM relay.direct_threads t
         JOIN relay.memberships m ON m.community_id = t.community_id AND m.user_id = $1
         JOIN relay.users peer ON peer.id = CASE WHEN t.lower_user = $1 THEN t.upper_user ELSE t.lower_user END
         WHERE (t.lower_user = $1 OR t.upper_user = $1)
           AND ($2::uuid IS NULL OR t.channel_id > $2)
         ORDER BY t.channel_id LIMIT 51",
    ).bind(actor.user_id).bind(cursor.after()).fetch_all(&app.pool).await?;
    Ok(Json(Page::new(
        threads.into_iter().map(Into::into).collect(),
        |thread: &DirectThread| thread.id,
    )))
}

async fn open(
    State(app): State<App>,
    actor: Actor,
    Ids(peer): Ids<Uuid>,
) -> Result<Json<DirectThread>> {
    if peer == actor.user_id {
        return Err(ApiError::Invalid("cannot_message_yourself"));
    }
    let mut tx = app.pool.begin().await?;
    // Opening from both accounts and removing a friend serialize on the pair.
    let (lower, upper, username): (Uuid, Uuid, String) = sqlx::query_as(
        "SELECT f.lower_user, f.upper_user, u.username
         FROM relay.friendships f JOIN relay.users u ON u.id = $2
         JOIN relay.sessions s ON s.user_id = $1 AND s.id = $3 AND s.expires_at > now()
         WHERE f.lower_user = LEAST($1::uuid,$2::uuid)
           AND f.upper_user = GREATEST($1::uuid,$2::uuid) AND f.accepted
         FOR NO KEY UPDATE OF f FOR SHARE OF s",
    )
    .bind(actor.user_id)
    .bind(peer)
    .bind(actor.session_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    let existing: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT channel_id, community_id FROM relay.direct_threads WHERE lower_user = $1 AND upper_user = $2",
    ).bind(lower).bind(upper).fetch_optional(&mut *tx).await?;
    let (id, community_id) = if let Some(pair) = existing {
        pair
    } else {
        let community_id: Uuid = sqlx::query_scalar(
            "INSERT INTO relay.communities (name, direct) VALUES ('Direct conversation', true) RETURNING id",
        ).fetch_one(&mut *tx).await?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO relay.channels (community_id, name, kind, minimum_role)
             VALUES ($1, 'Direct messages', 0, 0) RETURNING id",
        )
        .bind(community_id)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO relay.direct_threads VALUES ($1, $2, $3, $4)")
            .bind(lower)
            .bind(upper)
            .bind(community_id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        (id, community_id)
    };
    sqlx::query(
        "INSERT INTO relay.memberships (community_id, user_id, role)
         VALUES ($1,$2,0), ($1,$3,0) ON CONFLICT DO NOTHING",
    )
    .bind(community_id)
    .bind(lower)
    .bind(upper)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(DirectThread {
        id,
        community_id,
        peer_id: peer,
        username,
    }))
}
