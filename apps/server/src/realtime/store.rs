use relay_protocol::v1::{TextAttachment, TextMessage, TextReply};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection, PgPool, Row};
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
    revision: i64,
    reply_to: Option<i64>,
    reply_author: Option<String>,
    reply_excerpt: Option<String>,
    command_result: bool,
    pub(super) attachment: Option<sqlx::types::Json<TextAttachment>>,
}

impl StoredText {
    pub(super) fn wire(self, channel: Uuid) -> TextMessage {
        let reply = self
            .reply_to
            .zip(self.reply_author.zip(self.reply_excerpt))
            .map(|(sequence, (author_username, excerpt))| TextReply {
                sequence: sequence as u64,
                author_username,
                excerpt,
            });
        TextMessage {
            id: self.id.to_string(),
            channel_id: channel.to_string(),
            sequence: self.sequence as u64,
            author_id: self.author_id.to_string(),
            author_username: self.author_username,
            text: self.body,
            created_at_ms: self.created_at_ms,
            reply,
            revision: (self.revision > 0).then_some(self.revision as u64),
            command_result: self.command_result,
            attachment: self.attachment.map(|value| Box::new(value.0)),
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
            "SELECT c.community_id, m.role, c.id FROM relay.channels c
              JOIN relay.memberships m ON m.community_id = c.community_id
              JOIN relay.sessions s ON s.user_id = m.user_id
              WHERE c.id = $1 AND s.id = $2 AND s.user_id = $3 AND s.expires_at > clock_timestamp()
                AND c.kind = $4 AND m.role >= c.minimum_role ", $locks
        )
    };
}
pub(super) use channel_scope;

macro_rules! message_columns {
    () => {
        "t.id, t.sequence, t.author_id, u.username AS author_username, t.body,
         floor(extract(epoch FROM t.created_at) * 1000)::bigint AS created_at_ms,
         t.revision, t.reply_to, t.reply_author, t.reply_excerpt,
         t.slash_invocation IS NOT NULL AS command_result, t.attachment"
    };
}
pub(super) use message_columns;

pub(super) async fn head(pool: &PgPool, actor: &Actor, channel: Uuid) -> Result<i64> {
    sqlx::query_scalar(concat!(
        "SELECT coalesce((SELECT max(sequence) FROM relay.text_messages WHERE channel_id = allowed.id), 0)
         FROM (", channel_scope!("FOR SHARE OF c, m, s"), ") allowed"
    ))
    .bind(channel)
    .bind(actor.session_id)
    .bind(actor.user_id)
    .bind(ChannelKind::Text)
    .fetch_optional(pool)
    .await?
    .ok_or(ApiError::NotFound)
}

type TextReceipts = Vec<std::result::Result<StoredText, &'static str>>;

pub(super) async fn append(
    pool: &PgPool,
    actor: &Actor,
    channel: Uuid,
    posts: &mut [super::batch::Post],
) -> Result<(TextReceipts, bool)> {
    let (keys, bodies): (Vec<_>, Vec<_>) = posts
        .iter()
        .map(|post| (post.key, post.body.as_str()))
        .unzip();
    let replies = posts.iter().map(|post| post.reply_to).collect::<Vec<_>>();
    // Drain the statement through commit before publishing any acknowledgements.
    let rows = sqlx::query(
        "SELECT * FROM relay.append_text_replies($1, $2, $3, $4, $5, $6) WITH ORDINALITY ORDER BY ordinality",
    )
    .bind(channel)
    .bind(actor.session_id)
    .bind(actor.user_id)
    .bind(keys)
    .bind(bodies)
    .bind(replies)
    .fetch_all(pool)
    .await?;
    if rows.is_empty() {
        session_live(pool, actor).await?;
        return Err(ApiError::NotFound);
    }
    if rows.len() != posts.len() {
        return Err(ApiError::Internal);
    }
    let mut inserted = false;
    let mut receipts = Vec::with_capacity(rows.len());
    for (row, post) in rows.into_iter().zip(posts) {
        let new: bool = row.try_get("inserted")?;
        inserted |= new;
        let error: Option<String> = row.try_get("error_code")?;
        let message = match error.as_deref() {
            Some("invalid_reply") => Err("invalid_reply"),
            Some("idempotency_conflict") => Err("idempotency_conflict"),
            Some(_) => return Err(ApiError::Internal),
            None => Ok(StoredText {
                id: row.try_get("message_id")?,
                sequence: row.try_get("message_sequence")?,
                author_id: actor.user_id,
                author_username: row.try_get("author_username")?,
                body: if new {
                    std::mem::take(&mut post.body)
                } else {
                    row.try_get("body")?
                },
                created_at_ms: row.try_get("created_at_ms")?,
                revision: row.try_get("revision")?,
                reply_to: row.try_get("reply_to")?,
                reply_author: row.try_get("reply_author")?,
                reply_excerpt: row.try_get("reply_excerpt")?,
                command_result: false,
                attachment: None,
            }),
        };
        receipts.push(message);
    }
    Ok((receipts, inserted))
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
    Ok(sqlx::query_as(concat!(
        "SELECT ",
        message_columns!(),
        ", t.slash_invocation
         FROM relay.text_messages t JOIN relay.users u ON u.id = t.author_id
         WHERE t.author_id = $1 AND t.client_message_id = $2 AND t.channel_id = $3",
    ))
    .bind(user)
    .bind(key)
    .bind(channel)
    .fetch_optional(connection)
    .await?)
}

pub(super) async fn create_slash(
    pool: &PgPool,
    actor: &Actor,
    channel: Uuid,
    key: Uuid,
    name: &str,
    argument: &str,
) -> Result<(StoredText, bool)> {
    let mut tx = pool.begin().await?;
    // Lock the channel through commit so visible sequences follow commit order.
    let (community, role, _): (Uuid, Role, Uuid) =
        sqlx::query_as(channel_scope!("FOR NO KEY UPDATE OF c FOR SHARE OF m, s"))
            .bind(channel)
            .bind(actor.session_id)
            .bind(actor.user_id)
            .bind(ChannelKind::Text)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ApiError::NotFound)?;
    let conflict = || ApiError::Conflict("idempotency_conflict");
    let invocation = Some(json!([name, argument]));
    // Return the committed result even if the definition changed since execution.
    if let Some(stored) = receipt(&mut tx, actor.user_id, channel, key).await? {
        if stored.slash_invocation != invocation {
            return Err(conflict());
        }
        tx.commit().await?;
        return Ok((stored.message, false));
    }
    let body = slash::render(
        &mut tx,
        community,
        channel,
        role,
        actor.user_id,
        name,
        argument,
    )
    .await?;
    let inserted = sqlx::query_as::<_, StoredText>(
        "INSERT INTO relay.text_messages (channel_id, sequence, author_id, client_message_id, body, slash_invocation)
         SELECT $1, coalesce(max(sequence), 0) + 1, $2, $3, $4, $5 FROM relay.text_messages WHERE channel_id = $1
         ON CONFLICT (author_id, client_message_id) DO NOTHING
         RETURNING id, sequence, author_id, (SELECT username FROM relay.users WHERE id = $2) AS author_username,
                   body, floor(extract(epoch FROM created_at) * 1000)::bigint AS created_at_ms,
                   revision, reply_to, reply_author, reply_excerpt, true AS command_result, attachment",
    ).bind(channel).bind(actor.user_id).bind(key).bind(&body).bind(&invocation)
        .fetch_optional(&mut *tx).await?;
    if let Some(message) = inserted {
        tx.commit().await?;
        return Ok((message, true));
    }
    let stored = receipt(&mut tx, actor.user_id, channel, key)
        .await?
        .ok_or_else(conflict)?;
    if stored.slash_invocation != invocation || stored.message.body != body {
        return Err(conflict());
    }
    tx.commit().await?;
    Ok((stored.message, false))
}

// A permitted empty channel yields one row with a null message. An inaccessible
// channel yields no rows. Keep the range and order static for the sequence index.
macro_rules! read_page {
    ($range:literal, $order:literal) => {
        concat!(
            "SELECT page.*,
                CASE WHEN $7::uuid[] IS NOT NULL THEN ARRAY(
                    SELECT DISTINCT s.user_id FROM relay.sessions s
                    JOIN relay.memberships m ON m.user_id = s.user_id
                    JOIN relay.channels c ON c.community_id = m.community_id
                    WHERE s.id = ANY($7) AND s.expires_at > now() AND c.id = $1 AND m.role >= c.minimum_role
                    ORDER BY s.user_id
                ) END AS online
             FROM (", channel_scope!("FOR SHARE OF c, m, s"), ") allowed
             LEFT JOIN LATERAL (
                 SELECT ", message_columns!(), "
                 FROM relay.text_messages t JOIN relay.users u ON u.id = t.author_id
                 WHERE t.channel_id = allowed.id AND t.sequence ", $range, " $5
                 ORDER BY t.sequence ", $order, " LIMIT $6
             ) page ON true ORDER BY page.sequence ", $order
        )
    };
}

pub(super) async fn history(
    pool: &PgPool,
    actor: &Actor,
    channel: Uuid,
    upper: i64,
    limit: u32,
) -> Result<(Vec<TextMessage>, Option<u64>)> {
    let mut rows = read(pool, actor, channel, Page::History { upper, limit })
        .await?
        .messages;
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
    pub(super) online: Option<Vec<Uuid>>,
}

pub(super) enum Page<'a> {
    History {
        upper: i64,
        limit: u32,
    },
    Live {
        after: i64,
        sessions: Option<&'a [Uuid]>,
    },
}

pub(super) async fn read(
    pool: &PgPool,
    actor: &Actor,
    channel: Uuid,
    page: Page<'_>,
) -> Result<Delta> {
    let (query, bound, limit, sessions) = match page {
        Page::History { upper, limit } => {
            (read_page!("<=", "DESC"), upper, i64::from(limit) + 1, None)
        }
        Page::Live { after, sessions } => {
            // A full burst often ends exactly on a page boundary. Look ahead
            // one row to avoid another round trip for an empty page.
            (read_page!(">", "ASC"), after, i64::from(PAGE) + 1, sessions)
        }
    };
    let rows = sqlx::query(query)
        .bind(channel)
        .bind(actor.session_id)
        .bind(actor.user_id)
        .bind(ChannelKind::Text)
        .bind(bound)
        .bind(limit)
        .bind(sessions)
        .fetch_all(pool)
        .await?;
    let first = rows.first().ok_or(ApiError::NotFound)?;
    let online = first.try_get("online")?;
    let messages = if first.try_get::<Option<Uuid>, _>("id")?.is_some() {
        rows.iter()
            .map(StoredText::from_row)
            .collect::<sqlx::Result<_>>()?
    } else {
        Vec::new()
    };
    Ok(Delta { messages, online })
}
