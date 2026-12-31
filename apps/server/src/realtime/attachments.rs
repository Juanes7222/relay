use std::{convert::Infallible, time::Duration};

use axum::{
    Json, Router,
    body::{Body, Bytes, to_bytes},
    extract::{Query, Request, State, rejection::QueryRejection},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use relay_protocol::{
    control::{
        CHAT_ATTACHMENT_DIGEST, MAX_CHAT_ATTACHMENT_BYTES, MAX_CHAT_FILENAME_BYTES,
        chat_attachment_digest,
    },
    v1::{TextAttachment, TextMessage},
};
use serde::Deserialize;
use sqlx::{PgConnection, types::Json as SqlJson};
use uuid::Uuid;

use super::{
    cursor,
    store::{self, StoredText, channel_scope, message_columns},
};
use crate::{
    api::{App, Ids},
    domain::ChannelKind,
    error::{ApiError, Result},
    identity::Actor,
};

const ACCOUNT_BYTES: i64 = 256 * 1024 * 1024;
const ACCOUNT_FILES: i64 = 1_000;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/text/{channel}/files", post(upload))
        .route("/text/{channel}/files/{sequence}", get(download))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Upload {
    name: String,
    key: Uuid,
}

async fn upload(
    State(app): State<App>,
    actor: Actor,
    Ids(channel): Ids<Uuid>,
    input: std::result::Result<Query<Upload>, QueryRejection>,
    request: Request,
) -> Result<Json<TextMessage>> {
    let Query(input) = input.map_err(|_| ApiError::Invalid("invalid_file_request"))?;
    let name = input.name.trim();
    if input.key.is_nil() || !valid_filename(name) {
        return Err(ApiError::Invalid("invalid_file_name"));
    }
    let declared = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok())
        .ok_or(ApiError::Invalid("file_size_required"))?;
    if declared == 0 || declared > MAX_CHAT_ATTACHMENT_BYTES {
        return Err(ApiError::Rejected(
            StatusCode::PAYLOAD_TOO_LARGE,
            "invalid_file_size",
        ));
    }
    let expected = request
        .headers()
        .get(CHAT_ATTACHMENT_DIGEST)
        .and_then(|value| value.to_str().ok())
        .filter(|hash| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        })
        .ok_or(ApiError::Invalid("invalid_file_digest"))?
        .to_owned();
    store::head(&app.pool, &actor, channel).await?;
    let _permit = app
        .transfers
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::Busy)?;
    let data = tokio::time::timeout(
        Duration::from_secs(110),
        to_bytes(request.into_body(), declared),
    )
    .await
    .map_err(|_| ApiError::Busy)?
    .map_err(|_| ApiError::Invalid("file_size_mismatch"))?;
    if data.len() != declared {
        return Err(ApiError::Invalid("file_size_mismatch"));
    }
    let (data, sha256) = tokio::task::spawn_blocking(move || {
        let sha256 = chat_attachment_digest(&data);
        (data, sha256)
    })
    .await
    .map_err(|_| ApiError::Internal)?;
    if sha256 != expected {
        return Err(ApiError::Invalid("file_digest_mismatch"));
    }
    let metadata = TextAttachment {
        name: name.to_owned(),
        size: data.len() as u64,
        sha256,
        image: is_image(&data),
    };
    let mut tx = app.pool.begin().await?;
    sqlx::query("INSERT INTO relay.file_uploaders VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(actor.user_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT user_id FROM relay.file_uploaders WHERE user_id = $1 FOR UPDATE")
        .bind(actor.user_id)
        .fetch_one(&mut *tx)
        .await?;
    let existing = find_by_key(&mut tx, &actor, channel, input.key).await?;
    if let Some(existing) = existing {
        lock_channel(&mut tx, &actor, channel).await?;
        if existing
            .attachment
            .as_ref()
            .is_none_or(|file| file.0 != metadata)
        {
            return Err(ApiError::Conflict("idempotency_conflict"));
        }
        tx.commit().await?;
        return Ok(Json(existing.wire(channel)));
    }
    let (bytes, files): (i64, i64) = sqlx::query_as(
        "SELECT coalesce(sum(size_bytes), 0), count(*) FROM relay.text_files WHERE owner_id = $1",
    )
    .bind(actor.user_id)
    .fetch_one(&mut *tx)
    .await?;
    if bytes + declared as i64 > ACCOUNT_BYTES || files >= ACCOUNT_FILES {
        return Err(ApiError::Conflict("attachment_quota"));
    }
    // Write the large value before taking the lock shared with text sends.
    // The blob remains invisible until the linked message commits.
    let file_id: Uuid = sqlx::query_scalar(
        "INSERT INTO relay.text_files (channel_id, owner_id, size_bytes, data) VALUES ($1,$2,$3,$4) RETURNING id",
    ).bind(channel).bind(actor.user_id).bind(declared as i32)
        .bind(data.as_ref()).fetch_one(&mut *tx).await?;
    lock_channel(&mut tx, &actor, channel).await?;
    let inserted: Option<i64> = sqlx::query_scalar(
        "INSERT INTO relay.text_messages (channel_id, sequence, author_id, client_message_id, body, attachment)
         SELECT $1, coalesce(max(sequence), 0) + 1, $2, $3, $4, $5
         FROM relay.text_messages WHERE channel_id = $1
         ON CONFLICT (author_id, client_message_id) DO NOTHING RETURNING sequence",
    ).bind(channel).bind(actor.user_id).bind(input.key).bind(name).bind(SqlJson(metadata))
        .fetch_optional(&mut *tx).await?;
    let sequence = inserted.ok_or(ApiError::Conflict("idempotency_conflict"))?;
    sqlx::query("UPDATE relay.text_files SET sequence = $2 WHERE id = $1")
        .bind(file_id)
        .bind(sequence)
        .execute(&mut *tx)
        .await?;
    let message = find_by_key(&mut tx, &actor, channel, input.key)
        .await?
        .ok_or(ApiError::Internal)?;
    tx.commit().await?;
    app.realtime.bump(channel);
    Ok(Json(message.wire(channel)))
}

async fn lock_channel(tx: &mut PgConnection, actor: &Actor, channel: Uuid) -> Result<()> {
    sqlx::query(channel_scope!("FOR NO KEY UPDATE OF c FOR SHARE OF m, s"))
        .bind(channel)
        .bind(actor.session_id)
        .bind(actor.user_id)
        .bind(ChannelKind::Text)
        .fetch_optional(tx)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(())
}

async fn find_by_key(
    tx: &mut PgConnection,
    actor: &Actor,
    channel: Uuid,
    key: Uuid,
) -> Result<Option<StoredText>> {
    Ok(sqlx::query_as(concat!(
        "SELECT ",
        message_columns!(),
        " FROM relay.text_messages t JOIN relay.users u ON u.id = t.author_id
         WHERE t.author_id = $1 AND t.channel_id = $2 AND t.client_message_id = $3",
    ))
    .bind(actor.user_id)
    .bind(channel)
    .bind(key)
    .fetch_optional(tx)
    .await?)
}

async fn download(
    State(app): State<App>,
    actor: Actor,
    Ids((channel, sequence)): Ids<(Uuid, u64)>,
) -> Result<Response> {
    let sequence = cursor(sequence)?;
    let permit = app
        .transfers
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::Busy)?;
    let data: Vec<u8> = sqlx::query_scalar(concat!(
        "SELECT f.data FROM (",
        channel_scope!("FOR SHARE OF c, m, s"),
        ") allowed
         JOIN relay.text_files f ON f.channel_id = allowed.id WHERE f.sequence = $5",
    ))
    .bind(channel)
    .bind(actor.session_id)
    .bind(actor.user_id)
    .bind(ChannelKind::Text)
    .bind(sequence)
    .fetch_optional(&app.pool)
    .await?
    .ok_or(ApiError::NotFound)?;
    let len = data.len();
    let stream = futures_util::stream::unfold(
        (Bytes::from(data), permit),
        |(mut data, permit)| async move {
            if data.is_empty() {
                return None;
            }
            let chunk = data.split_to(data.len().min(64 * 1024));
            Some((Ok::<_, Infallible>(chunk), (data, permit)))
        },
    );
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
            (header::CONTENT_LENGTH, len.to_string()),
            (header::CONTENT_DISPOSITION, "attachment".to_owned()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}

fn valid_filename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_CHAT_FILENAME_BYTES
        && !matches!(name, "." | "..")
        && !name.chars().any(|ch| {
            ch.is_control() || matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
}

fn is_image(data: &[u8]) -> bool {
    data.starts_with(b"\x89PNG\r\n\x1a\n")
        || data.starts_with(b"\xff\xd8\xff")
        || data.starts_with(b"GIF87a")
        || data.starts_with(b"GIF89a")
        || (data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP"))
}
