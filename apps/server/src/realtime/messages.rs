use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    routing::{get, post, put},
};
use relay_protocol::{
    control::{MAX_TEXT_REVISIONS, MAX_TEXT_SEARCH_BYTES, TextEdit, TextPage, TextSearch},
    v1::TextMessage,
};
use uuid::Uuid;

use super::{
    batch::validate_text,
    cursor,
    store::{self, StoredText, channel_scope, message_columns},
};
use crate::{
    api::{App, Body, Ids},
    domain::{self, ChannelKind},
    error::{ApiError, Result},
    identity::Actor,
};

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/text/{channel}/search", post(search))
        .route("/text/{channel}/revisions", post(revisions))
        .route("/text/{channel}/context/{sequence}", get(context))
        .route(
            "/text/{channel}/messages/{sequence}",
            put(edit).layer(DefaultBodyLimit::max(10 * 1024)),
        )
}

async fn search(
    State(app): State<App>,
    actor: Actor,
    Ids(channel): Ids<Uuid>,
    Body(request): Body<TextSearch>,
) -> Result<Json<TextPage>> {
    let query = request.query.trim();
    let author = request
        .author
        .as_deref()
        .map(domain::username)
        .transpose()?;
    if query.len() > MAX_TEXT_SEARCH_BYTES
        || (query.is_empty() && author.is_none())
        || query.chars().any(char::is_control)
    {
        return Err(ApiError::Invalid("invalid_text_search"));
    }
    let upper = request.before.map(cursor).transpose()?.unwrap_or(i64::MAX);
    let mut messages = sqlx::query_as::<_, StoredText>(concat!(
        "WITH allowed AS (", channel_scope!("FOR SHARE OF c, m, s"), ")
         SELECT ", message_columns!(), "
         FROM allowed JOIN relay.text_messages t ON t.channel_id = allowed.id
         JOIN relay.users u ON u.id = t.author_id
         WHERE t.sequence < $5 AND ($6::text = '' OR
             to_tsvector('pg_catalog.simple', t.body) @@ websearch_to_tsquery('pg_catalog.simple', $6))
             AND ($7::text IS NULL OR u.username = $7)
         ORDER BY t.sequence DESC LIMIT $8",
    )).bind(channel).bind(actor.session_id).bind(actor.user_id).bind(ChannelKind::Text)
        .bind(upper).bind(query).bind(author).bind(i64::from(store::PAGE) + 1)
        .fetch_all(&app.pool).await?;
    if messages.is_empty() {
        store::head(&app.pool, &actor, channel).await?;
    }
    let next_before = if messages.len() > store::PAGE as usize {
        messages.pop();
        messages.last().map(|row| row.sequence as u64)
    } else {
        None
    };
    Ok(Json(TextPage {
        messages: messages.into_iter().map(|row| row.wire(channel)).collect(),
        next_before,
    }))
}

async fn revisions(
    State(app): State<App>,
    actor: Actor,
    Ids(channel): Ids<Uuid>,
    Body(known): Body<Vec<(u64, u64)>>,
) -> Result<Json<Vec<TextMessage>>> {
    if known.len() > MAX_TEXT_REVISIONS {
        return Err(ApiError::Invalid("revision_limit"));
    }
    let (sequences, versions): (Vec<_>, Vec<_>) = known
        .into_iter()
        .map(|(sequence, version)| Ok((cursor(sequence)?, cursor(version)?)))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .unzip();
    let rows = sqlx::query_as::<_, StoredText>(concat!(
        "WITH allowed AS (",
        channel_scope!("FOR SHARE OF c, m, s"),
        ")
         SELECT ",
        message_columns!(),
        "
         FROM allowed JOIN relay.text_messages t ON t.channel_id = allowed.id
         JOIN relay.users u ON u.id = t.author_id
         JOIN unnest($5::bigint[], $6::bigint[]) AS known(sequence, version)
             ON known.sequence = t.sequence AND t.revision > known.version
         ORDER BY t.sequence DESC LIMIT $7",
    ))
    .bind(channel)
    .bind(actor.session_id)
    .bind(actor.user_id)
    .bind(ChannelKind::Text)
    .bind(sequences)
    .bind(versions)
    .bind(i64::from(store::PAGE))
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(
        rows.into_iter().map(|row| row.wire(channel)).collect(),
    ))
}

async fn context(
    State(app): State<App>,
    actor: Actor,
    Ids((channel, sequence)): Ids<(Uuid, u64)>,
) -> Result<Json<TextPage>> {
    let sequence = cursor(sequence)?;
    let (messages, next_before) =
        store::history(&app.pool, &actor, channel, sequence, store::PAGE).await?;
    if messages
        .first()
        .is_none_or(|row| row.sequence != sequence as u64)
    {
        return Err(ApiError::NotFound);
    }
    Ok(Json(TextPage {
        messages,
        next_before,
    }))
}

async fn edit(
    State(app): State<App>,
    actor: Actor,
    Ids((channel, sequence)): Ids<(Uuid, u64)>,
    Body(request): Body<TextEdit>,
) -> Result<Json<TextMessage>> {
    validate_text(&request.text)?;
    let sequence = cursor(sequence)?;
    let revision = cursor(request.revision)?;
    let mut tx = app.pool.begin().await?;
    let (current_body, current_revision): (String, i64) = sqlx::query_as(concat!(
        "SELECT t.body, t.revision FROM (",
        channel_scope!("FOR SHARE OF c, m, s"),
        ") allowed
         JOIN relay.text_messages t ON t.channel_id = allowed.id
         WHERE t.sequence = $5 AND t.author_id = $3 AND t.slash_invocation IS NULL AND t.attachment IS NULL
         FOR UPDATE OF t",
    ))
    .bind(channel)
    .bind(actor.session_id)
    .bind(actor.user_id)
    .bind(ChannelKind::Text)
    .bind(sequence)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    if current_body != request.text {
        if current_revision != revision {
            return Err(ApiError::Conflict("text_edit_conflict"));
        }
        sqlx::query(
            "UPDATE relay.text_messages SET initial_body = coalesce(initial_body, body),
                 body = $3, revision = revision + 1 WHERE channel_id = $1 AND sequence = $2",
        )
        .bind(channel)
        .bind(sequence)
        .bind(request.text)
        .execute(&mut *tx)
        .await?;
    }
    let row = sqlx::query_as::<_, StoredText>(concat!(
        "SELECT ",
        message_columns!(),
        " FROM relay.text_messages t JOIN relay.users u ON u.id = t.author_id
         WHERE t.channel_id = $1 AND t.sequence = $2",
    ))
    .bind(channel)
    .bind(sequence)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(row.wire(channel)))
}
