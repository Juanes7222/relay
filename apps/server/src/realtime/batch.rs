use axum::extract::ws::{Message, WebSocket};
use futures_util::FutureExt;
use prost::Message as _;
use relay_protocol::v1::{
    Envelope, MAX_TEXT_BYTES, PROTOCOL_MAJOR, TextAccepted, envelope::Payload,
};
use tokio::time::Instant;
use uuid::Uuid;

use super::{Client, Rate, error_code, send, send_error, store, uuid, valid_request_id};
use crate::error::{ApiError, Result};

const MAX_BATCH: usize = 12;

pub(super) struct Post {
    request: String,
    channel: Uuid,
    pub(super) key: Uuid,
    pub(super) body: String,
    pub(super) reply_to: Option<i64>,
}

pub(super) fn validate_text(body: &str) -> Result<()> {
    if body.len() > MAX_TEXT_BYTES
        || body.trim().is_empty()
        || body
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
    {
        return Err(ApiError::Invalid("invalid_text"));
    }
    Ok(())
}

impl Post {
    pub(super) fn parse(id: String, payload: Payload) -> Result<Self> {
        let (input, reply_to) = match payload {
            Payload::CreateText(input) => (input, None),
            Payload::CreateTextReply(reply) => (
                reply.message.ok_or(ApiError::Invalid("invalid_reply"))?,
                Some(super::cursor(reply.reply_to)?),
            ),
            _ => return Err(ApiError::Invalid("unsupported_command")),
        };
        let channel = uuid(&input.channel_id)?;
        let key = uuid(&input.client_message_id)?;
        validate_text(&input.text)?;
        Ok(Self {
            request: id,
            channel,
            key,
            body: input.text,
            reply_to,
        })
    }

    fn following(frame: &Message, channel: Uuid) -> Option<Self> {
        let Message::Binary(bytes) = frame else {
            return None;
        };
        let request = Envelope::decode(bytes.clone()).ok()?;
        if request.protocol_major != PROTOCOL_MAJOR || !valid_request_id(&request.message_id) {
            return None;
        }
        let post = Self::parse(request.message_id, request.payload?).ok()?;
        (post.channel == channel).then_some(post)
    }
}

impl Client {
    pub(super) async fn publish_batch(
        &self,
        socket: &mut WebSocket,
        first: Post,
        rate: &mut Rate,
        pending: &mut Option<std::result::Result<Message, axum::Error>>,
    ) -> std::result::Result<(), ()> {
        let started = Instant::now();
        let channel = first.channel;
        let mut posts = vec![first];
        // Never wait for a second frame. Preserve the first boundary frame for
        // normal processing, including control frames and malformed commands.
        while posts.len() < MAX_BATCH && rate.budget >= 1.0 {
            let Some(incoming) = socket.recv().now_or_never() else {
                break;
            };
            let frame = incoming.unwrap_or(Ok(Message::Close(None)));
            let Some(post) = frame
                .as_ref()
                .ok()
                .and_then(|frame| Post::following(frame, channel))
            else {
                *pending = Some(frame);
                break;
            };
            rate.budget -= 1.0;
            posts.push(post);
        }
        let result = store::append(&self.app.pool, &self.actor, channel, &mut posts).await;
        let (receipts, inserted) = match result {
            Ok(receipts) => receipts,
            Err(ApiError::NotFound) => {
                for post in posts {
                    send_error(socket, &post.request, "not_found", false, None).await?;
                }
                return Ok(());
            }
            Err(error) => {
                send_error(socket, &posts[0].request, error_code(&error), true, None).await?;
                return Err(());
            }
        };
        if inserted {
            self.app.realtime.bump(channel);
        }
        tracing::trace!(
            inserted,
            count = posts.len(),
            elapsed_us = started.elapsed().as_micros(),
            "realtime text committed"
        );
        for (post, receipt) in posts.into_iter().zip(receipts) {
            match receipt {
                Ok(receipt) => {
                    let payload = Payload::TextAccepted(TextAccepted {
                        client_message_id: post.key.to_string(),
                        message: Some(receipt.wire(channel)),
                    });
                    send(socket, &post.request, None, payload).await?;
                }
                Err(code) => send_error(socket, &post.request, code, false, None).await?,
            }
        }
        Ok(())
    }
}
