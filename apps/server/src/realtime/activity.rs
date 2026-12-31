use std::collections::HashSet;

use axum::{Json, extract::State};
use relay_protocol::control::{
    ACTIVITY_COUNT_LIMIT, MAX_ACTIVITY_CHANNELS, TextActivity, TextActivityRequest,
};
use sqlx::FromRow;
use uuid::Uuid;

use crate::{
    api::{App, Body},
    domain::ChannelKind,
    error::{ApiError, Result},
    identity::Actor,
};

pub(super) async fn sync(
    State(app): State<App>,
    actor: Actor,
    Body(request): Body<Vec<TextActivityRequest>>,
) -> Result<Json<Vec<TextActivity>>> {
    if request.len() > MAX_ACTIVITY_CHANNELS {
        return Err(ApiError::Invalid("activity_channel_limit"));
    }
    let mut seen = HashSet::new();
    let mut channels = Vec::with_capacity(request.len());
    let mut marks = Vec::with_capacity(request.len());
    for item in request {
        if item.channel_id.is_nil() || !seen.insert(item.channel_id) {
            return Err(ApiError::Invalid("invalid_activity_channel"));
        }
        channels.push(item.channel_id);
        marks.push(super::cursor(item.read_through.unwrap_or_default())?);
    }
    let rows = sqlx::query_as::<_, ActivityRow>(include_str!("activity.sql"))
        .bind(actor.session_id)
        .bind(actor.user_id)
        .bind(channels)
        .bind(marks)
        .bind(ChannelKind::Text)
        .bind(i64::from(ACTIVITY_COUNT_LIMIT))
        .fetch_all(&app.pool)
        .await?;
    Ok(Json(
        rows.into_iter().map(ActivityRow::into_activity).collect(),
    ))
}

#[derive(FromRow)]
struct ActivityRow {
    channel_id: Uuid,
    head: i64,
    read_through: i64,
    unread: i64,
    mentions: i64,
    latest_unread: i64,
    latest_mention: i64,
}

impl ActivityRow {
    fn into_activity(self) -> TextActivity {
        TextActivity {
            channel_id: self.channel_id,
            head: self.head as u64,
            read_through: self.read_through as u64,
            unread: self.unread as u32,
            mentions: self.mentions as u32,
            latest_unread: self.latest_unread as u64,
            latest_mention: self.latest_mention as u64,
        }
    }
}
