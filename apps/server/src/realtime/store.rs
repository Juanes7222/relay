use relay_protocol::v1::TextMessage;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::{
    domain::{ChannelKind, Role},
    error::{ApiError, Result},
    identity::Actor,
    slash,
};

pub(super) const PAGE: u32 = 12;

#[derive(sqlx::FromRow)]
pub(super) struct StoredText {
    id: Uuid,
    pub(super) sequence: i64,
    author_id: Uuid,
    author_username: String,
    body: String,
    created_at_ms: i64,
}

impl StoredText {
    pub(super) fn wire(self, channel: Uuid) -> TextMessage {
        TextMessage {
            id: self.id.to_string(),
            channel_id: channel.to_string(),
            sequence: self.sequence as u64,
            author_id: self.author_id.to_string(),
            author_username: self.author_username,
            text: self.body,
            created_at_ms: self.created_at_ms,
        }
    }
}

pub(super) async fn session_live(pool: &PgPool, actor: &Actor) -> Result<()> {
    let live: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM relay.sessions WHERE id = $1 AND user_id = $2 AND expires_at > now())",
    ).bind(actor.session_id).bind(actor.user_id).fetch_one(pool).await?;
    if live {
        Ok(())
    } else {
        Err(ApiError::Unauthorized)
    }
}

pub(super) async fn visible_channels(
    pool: &PgPool,
    actor: &Actor,
    channels: &[Uuid],
) -> Result<Vec<Uuid>> {
    let (live, visible): (bool, Vec<Uuid>) = sqlx::query_as(
        "WITH active AS (
             SELECT user_id FROM relay.sessions WHERE id = $1 AND user_id = $2 AND expires_at > now()
         )
         SELECT EXISTS (SELECT 1 FROM active),
             ARRAY(SELECT c.id FROM relay.channels c
                   JOIN relay.memberships m ON m.community_id = c.community_id
                   JOIN active ON active.user_id = m.user_id
                   WHERE c.id = ANY($3) AND c.kind = $4 AND m.role >= c.minimum_role)",
    )
    .bind(actor.session_id)
    .bind(actor.user_id)
    .bind(channels)
    .bind(ChannelKind::Text)
    .fetch_one(pool)
    .await?;
    if live {
        Ok(visible)
    } else {
        Err(ApiError::Unauthorized)
    }
}

macro_rules! channel_scope {
    ($locks:literal) => {
        concat!(
            "SELECT c.community_id, m.role FROM relay.channels c
              JOIN relay.memberships m ON m.community_id = c.community_id
              JOIN relay.sessions s ON s.user_id = m.user_id
              WHERE c.id = $1 AND s.id = $2 AND s.user_id = $3 AND s.expires_at > clock_timestamp()
                AND c.kind = $4 AND m.role >= c.minimum_role ", $locks
        )
    };
}

async fn authorize(
    tx: &mut PgConnection,
    actor: &Actor,
    channel: Uuid,
    write: bool,
) -> Result<(Uuid, Role)> {
    let query = if write {
        channel_scope!("FOR NO KEY UPDATE OF c FOR SHARE OF m, s")
    } else {
        channel_scope!("FOR SHARE OF c, m, s")
    };
    sqlx::query_as(query)
        .bind(channel)
        .bind(actor.session_id)
        .bind(actor.user_id)
        .bind(ChannelKind::Text)
        .fetch_optional(tx)
        .await?
        .ok_or(ApiError::NotFound)
}

pub(super) async fn head(pool: &PgPool, actor: &Actor, channel: Uuid) -> Result<i64> {
    let mut tx = pool.begin().await?;
    authorize(&mut tx, actor, channel, false).await?;
    let latest = sqlx::query_scalar(
        "SELECT coalesce(max(sequence), 0) FROM relay.text_messages WHERE channel_id = $1",
    )
    .bind(channel)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(latest)
}

pub(super) enum TextInput<'a> {
    Plain(&'a str),
    Slash { name: &'a str, argument: &'a str },
}

#[derive(sqlx::FromRow)]
struct Receipt {
    #[sqlx(flatten)]
    message: StoredText,
    slash_invocation: Option<Value>,
}

async fn receipt(
    connection: &mut PgConnection,
    user: Uuid,
    channel: Uuid,
    key: Uuid,
) -> Result<Option<Receipt>> {
    Ok(sqlx::query_as(
        "SELECT t.id, t.sequence, t.author_id, u.username AS author_username, t.body, t.slash_invocation,
                floor(extract(epoch FROM t.created_at) * 1000)::bigint AS created_at_ms
         FROM relay.text_messages t JOIN relay.users u ON u.id = t.author_id
         WHERE t.author_id = $1 AND t.client_message_id = $2 AND t.channel_id = $3",
    )
    .bind(user).bind(key).bind(channel).fetch_optional(connection).await?)
}

pub(super) async fn create(
    pool: &PgPool,
    actor: &Actor,
    channel: Uuid,
    key: Uuid,
    input: TextInput<'_>,
) -> Result<(StoredText, bool)> {
    let mut tx = pool.begin().await?;
    // Lock the channel through commit so visible sequences follow commit order.
    let (community, role) = authorize(&mut tx, actor, channel, true).await?;
    let conflict = || ApiError::Conflict("idempotency_conflict");
    let (body, invocation) = match input {
        TextInput::Plain(text) => (std::borrow::Cow::Borrowed(text), None),
        TextInput::Slash { name, argument } => {
            let invocation = Some(json!([name, argument]));
            // Return the committed result even if the definition changed since execution.
            if let Some(stored) = receipt(&mut tx, actor.user_id, channel, key).await? {
                if stored.slash_invocation != invocation {
                    return Err(conflict());
                }
                tx.commit().await?;
                return Ok((stored.message, false));
            }
            let text = slash::render(
                &mut tx,
                community,
                channel,
                role,
                actor.user_id,
                name,
                argument,
            )
            .await?;
            (std::borrow::Cow::Owned(text), invocation)
        }
    };
    let inserted = sqlx::query(
        "INSERT INTO relay.text_messages (channel_id, sequence, author_id, client_message_id, body, slash_invocation)
         SELECT $1, coalesce(max(sequence), 0) + 1, $2, $3, $4, $5 FROM relay.text_messages WHERE channel_id = $1
         ON CONFLICT (author_id, client_message_id) DO NOTHING",
    ).bind(channel).bind(actor.user_id).bind(key).bind(body.as_ref()).bind(&invocation)
        .execute(&mut *tx).await?.rows_affected() > 0;
    let stored = receipt(&mut tx, actor.user_id, channel, key)
        .await?
        .ok_or_else(conflict)?;
    if stored.slash_invocation != invocation || stored.message.body != body {
        return Err(conflict());
    }
    tx.commit().await?;
    Ok((stored.message, inserted))
}

pub(super) async fn history(
    pool: &PgPool,
    actor: &Actor,
    channel: Uuid,
    upper: i64,
    limit: u32,
) -> Result<(Vec<TextMessage>, Option<u64>)> {
    let mut tx = pool.begin().await?;
    authorize(&mut tx, actor, channel, false).await?;
    let mut rows: Vec<StoredText> = sqlx::query_as(
        "SELECT t.id, t.sequence, t.author_id, u.username AS author_username, t.body,
                floor(extract(epoch FROM t.created_at) * 1000)::bigint AS created_at_ms
         FROM relay.text_messages t JOIN relay.users u ON u.id = t.author_id
         WHERE t.channel_id = $1 AND t.sequence <= $2 ORDER BY t.sequence DESC LIMIT $3",
    )
    .bind(channel)
    .bind(upper)
    .bind(i64::from(limit) + 1)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let next_before = if rows.len() > limit as usize {
        rows.pop();
        rows.last().map(|item| item.sequence as u64)
    } else {
        None
    };
    Ok((
        rows.into_iter().map(|row| row.wire(channel)).collect(),
        next_before,
    ))
}

pub(super) struct Delta {
    pub(super) messages: Vec<StoredText>,
    pub(super) online: Vec<Uuid>,
}

pub(super) async fn delta(
    pool: &PgPool,
    actor: &Actor,
    channel: Uuid,
    after: i64,
    sessions: &[Uuid],
) -> Result<Delta> {
    let mut tx = pool.begin().await?;
    authorize(&mut tx, actor, channel, false).await?;
    let messages = sqlx::query_as(
        "SELECT t.id, t.sequence, t.author_id, u.username AS author_username, t.body,
                floor(extract(epoch FROM t.created_at) * 1000)::bigint AS created_at_ms
         FROM relay.text_messages t JOIN relay.users u ON u.id = t.author_id
         WHERE t.channel_id = $1 AND t.sequence > $2 ORDER BY t.sequence LIMIT $3",
    )
    .bind(channel)
    .bind(after)
    .bind(i64::from(PAGE))
    .fetch_all(&mut *tx)
    .await?;
    let online = sqlx::query_scalar(
        "SELECT DISTINCT s.user_id FROM relay.sessions s
         JOIN relay.memberships m ON m.user_id = s.user_id
         JOIN relay.channels c ON c.community_id = m.community_id
         WHERE s.id = ANY($1) AND s.expires_at > now() AND c.id = $2 AND m.role >= c.minimum_role
         ORDER BY s.user_id",
    )
    .bind(sessions)
    .bind(channel)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Delta { messages, online })
}
