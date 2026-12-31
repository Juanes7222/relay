mod activity;
mod attachments;
mod batch;
mod hub;
mod messages;
mod store;

pub(crate) use hub::Hub;

use std::{collections::HashMap, future::pending, time::Duration};

use axum::{
    Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    response::Response,
    routing::get,
};
use prost::Message as _;
use relay_protocol::v1::{
    Envelope, MAX_REALTIME_BYTES, PROTOCOL_MAJOR, RealtimeError, ServerHello, TextAccepted,
    TextCreated, TextHistory, TextPresence, TextSubscription, envelope::Payload,
};
use tokio::time::{self, Instant, MissedTickBehavior};
use uuid::Uuid;

use crate::{
    api::App,
    error::{ApiError, Result},
    identity::Actor,
};

const MAX_SUBSCRIPTIONS: usize = 8;
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
const PING_INTERVAL: Duration = Duration::from_secs(20);
const PONG_TIMEOUT: Duration = Duration::from_secs(10);
const ACCESS_CHECK: Duration = Duration::from_secs(2);
const REPLAY_CHECK: Duration = Duration::from_secs(10);

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/realtime", get(upgrade))
        .route("/text/activity", axum::routing::post(activity::sync))
        .merge(messages::routes())
        .merge(attachments::routes())
}

async fn upgrade(State(app): State<App>, actor: Actor, ws: WebSocketUpgrade) -> Result<Response> {
    let connection = app.realtime.connect(&actor)?;
    Ok(ws
        .read_buffer_size(8192)
        .write_buffer_size(0)
        .max_write_buffer_size(MAX_REALTIME_BYTES * 2)
        .max_message_size(MAX_REALTIME_BYTES)
        .max_frame_size(MAX_REALTIME_BYTES)
        .on_upgrade(move |mut socket| async move {
            if run(&mut socket, app, actor, connection).await.is_err() {
                tracing::debug!("realtime socket closed after transport failure");
            }
        }))
}

struct Subscription {
    membership: hub::Membership,
    cursor: i64,
    seen_revision: Option<u64>,
    seen_presence: Option<u64>,
    online: Option<Vec<Uuid>>,
}

struct Client {
    app: App,
    actor: Actor,
    connection: hub::Connection,
    subscriptions: HashMap<Uuid, Subscription>,
}

async fn run(
    socket: &mut WebSocket,
    app: App,
    actor: Actor,
    connection: hub::Connection,
) -> std::result::Result<(), ()> {
    let mut shutdown = connection.shutdown();
    let hello = tokio::select! {
        _ = shutdown_signal(&mut shutdown) => return Ok(()),
        result = time::timeout(HELLO_TIMEOUT, read_hello(socket)) => result,
    };
    let Ok(Some(hello)) = hello else {
        send_error(socket, "", "expected_client_hello", true, None).await?;
        return Ok(());
    };
    if !matches!(hello.payload, Some(Payload::ClientHello(ref hello))
        if hello.supported_protocol_majors.contains(&PROTOCOL_MAJOR))
    {
        send_error(
            socket,
            &hello.message_id,
            "unsupported_protocol",
            true,
            None,
        )
        .await?;
        return Ok(());
    }
    send(
        socket,
        &hello.message_id,
        None,
        Payload::ServerHello(ServerHello {
            selected_protocol_major: PROTOCOL_MAJOR,
        }),
    )
    .await?;

    let mut client = Client {
        app,
        actor,
        connection,
        subscriptions: HashMap::new(),
    };
    let mut access = time::interval_at(Instant::now() + ACCESS_CHECK, ACCESS_CHECK);
    access.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut reconcile = time::interval_at(Instant::now() + REPLAY_CHECK, REPLAY_CHECK);
    reconcile.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut heartbeat = time::interval_at(Instant::now() + PING_INTERVAL, PING_INTERVAL);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut awaiting_pong: Option<(u64, Instant)> = None;
    let mut ping_id = 0u64;
    let mut rate = Rate::new();
    let mut pending_frame = None;
    loop {
        tokio::select! {
            _ = shutdown_signal(&mut shutdown) => break,
            _ = heartbeat.tick() => {
                ping_id = ping_id.wrapping_add(1);
                write(socket, Message::Ping(ping_id.to_be_bytes().to_vec().into())).await?;
                awaiting_pong = Some((ping_id, Instant::now() + PONG_TIMEOUT));
            }
            _ = pong_expiry(awaiting_pong) => {
                tracing::debug!("realtime heartbeat timed out");
                break;
            }
            _ = access.tick() => {
                match client.check_access().await {
                    Ok(removed) => {
                        for channel in removed {
                            send_error(socket, "", "subscription_revoked", false, Some(channel)).await?;
                        }
                    }
                    Err(error) => {
                        send_error(socket, "", error_code(&error), true, None).await?;
                        break;
                    }
                }
            }
            _ = reconcile.tick() => client.flush(socket, true).await?,
            _ = client.connection.wake.notified() => client.flush(socket, false).await?,
            frame = async {
                match pending_frame.take() {
                    Some(frame) => Some(frame),
                    None => socket.recv().await,
                }
            } => {
                match frame {
                    Some(Ok(Message::Pong(bytes))) => {
                        if awaiting_pong.is_some_and(|(id, _)| bytes.as_ref() == id.to_be_bytes()) {
                            awaiting_pong = None;
                        } else if !rate.allow() {
                            break;
                        }
                    }
                    Some(Ok(Message::Binary(bytes))) => {
                        if !rate.allow() {
                            send_error(socket, "", "rate_limited", true, None).await?;
                            break;
                        }
                        let Ok(request) = Envelope::decode(bytes) else {
                            send_error(socket, "", "malformed_envelope", true, None).await?;
                            break;
                        };
                        if request.protocol_major != PROTOCOL_MAJOR || !valid_request_id(&request.message_id) {
                            send_error(socket, "", "invalid_envelope", true, None).await?;
                            break;
                        }
                        let reply = if let Some(input @ (Payload::CreateText(_) | Payload::CreateTextReply(_))) = request.payload {
                            match batch::Post::parse(request.message_id.clone(), input) {
                                Ok(post) => {
                                    client.publish_batch(socket, post, &mut rate, &mut pending_frame).await?;
                                    continue;
                                }
                                Err(error) => Err(error),
                            }
                        } else if let Err(error) = store::session_live(&client.app.pool, &client.actor).await {
                            send_error(socket, &request.message_id, error_code(&error), true, None).await?;
                            break;
                        } else {
                            client.command(request.payload).await
                        };
                        match reply {
                            Ok(payload) => send(socket, &request.message_id, None, payload).await?,
                            Err(ApiError::Busy | ApiError::Internal) => {
                                send_error(socket, "", "unavailable", true, None).await?;
                                break;
                            }
                            Err(error) => send_error(socket, &request.message_id, error_code(&error), false, None).await?,
                        }
                    }
                    Some(Ok(Message::Ping(_))) => {
                        if !rate.allow() { break; }
                    }
                    Some(Ok(Message::Text(_))) => {
                        send_error(socket, "", "binary_required", true, None).await?;
                        break;
                    }
                    _ => break,
                }
            }
        }
    }
    let _ = write(socket, Message::Close(None)).await;
    Ok(())
}

async fn read_hello(socket: &mut WebSocket) -> Option<Envelope> {
    loop {
        match socket.recv().await? {
            Ok(Message::Binary(bytes)) => {
                let envelope = Envelope::decode(bytes).ok()?;
                return valid_request_id(&envelope.message_id).then_some(envelope);
            }
            Ok(Message::Ping(_) | Message::Pong(_)) => {}
            _ => return None,
        }
    }
}

async fn pong_expiry(awaiting: Option<(u64, Instant)>) {
    if let Some((_, deadline)) = awaiting {
        time::sleep_until(deadline).await;
    } else {
        pending::<()>().await;
    }
}

async fn shutdown_signal(stop: &mut tokio::sync::watch::Receiver<bool>) {
    let _ = stop.wait_for(|stopping| *stopping).await;
}

fn valid_request_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|byte| byte.is_ascii_graphic())
}

fn uuid(value: &str) -> Result<Uuid> {
    value
        .parse::<Uuid>()
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or(ApiError::Invalid("invalid_id"))
}

fn cursor(value: u64) -> Result<i64> {
    i64::try_from(value).map_err(|_| ApiError::Invalid("invalid_cursor"))
}

impl Client {
    async fn check_access(&mut self) -> Result<Vec<Uuid>> {
        let channels = self.subscriptions.keys().copied().collect::<Vec<_>>();
        let visible = store::visible_channels(&self.app.pool, &self.actor, &channels).await?;
        let removed = channels
            .into_iter()
            .filter(|id| !visible.contains(id))
            .collect::<Vec<_>>();
        for channel in &removed {
            self.subscriptions.remove(channel);
        }
        Ok(removed)
    }

    async fn command(&mut self, payload: Option<Payload>) -> Result<Payload> {
        match payload {
            Some(Payload::SubscribeText(input)) => {
                let channel = uuid(&input.channel_id)?;
                if self.subscriptions.len() >= MAX_SUBSCRIPTIONS
                    && !self.subscriptions.contains_key(&channel)
                {
                    return Err(ApiError::Invalid("subscription_limit"));
                }
                let requested = input.after.map(cursor).transpose()?;
                let head = store::head(&self.app.pool, &self.actor, channel).await?;
                let cursor = requested.unwrap_or(head);
                if cursor > head {
                    return Err(ApiError::Invalid("invalid_cursor"));
                }
                self.subscriptions.remove(&channel);
                self.subscriptions.insert(
                    channel,
                    Subscription {
                        membership: self.connection.subscribe(channel),
                        cursor,
                        seen_revision: None,
                        seen_presence: None,
                        online: None,
                    },
                );
                Ok(Payload::TextSubscription(TextSubscription {
                    channel_id: channel.to_string(),
                    active: true,
                    cursor: cursor as u64,
                }))
            }
            Some(Payload::UnsubscribeText(input)) => {
                let channel = uuid(&input.channel_id)?;
                self.subscriptions.remove(&channel);
                Ok(Payload::TextSubscription(TextSubscription {
                    channel_id: channel.to_string(),
                    active: false,
                    cursor: 0,
                }))
            }
            Some(Payload::InvokeSlashCommand(input)) => {
                let channel = uuid(&input.channel_id)?;
                let key = uuid(&input.client_message_id)?;
                crate::slash::validate_name(&input.name)?;
                crate::slash::validate_argument(&input.argument)?;
                self.publish_slash(channel, key, &input.name, &input.argument)
                    .await
            }
            Some(Payload::ReadTextHistory(input)) => {
                let channel = uuid(&input.channel_id)?;
                let upper = input
                    .before
                    .map(cursor)
                    .transpose()?
                    .map_or(i64::MAX, |before| before - 1);
                let limit = if input.limit == 0 {
                    store::PAGE
                } else {
                    input.limit.min(store::PAGE)
                };
                let (messages, next_before) =
                    store::history(&self.app.pool, &self.actor, channel, upper, limit).await?;
                Ok(Payload::TextHistory(TextHistory {
                    channel_id: channel.to_string(),
                    messages,
                    next_before,
                }))
            }
            _ => Err(ApiError::Invalid("unsupported_command")),
        }
    }

    async fn publish_slash(
        &self,
        channel: Uuid,
        key: Uuid,
        name: &str,
        argument: &str,
    ) -> Result<Payload> {
        let started = Instant::now();
        let (message, inserted) =
            store::create_slash(&self.app.pool, &self.actor, channel, key, name, argument).await?;
        if inserted {
            self.app.realtime.bump(channel);
        }
        tracing::trace!(
            inserted,
            elapsed_us = started.elapsed().as_micros(),
            "realtime text committed"
        );
        Ok(Payload::TextAccepted(TextAccepted {
            client_message_id: key.to_string(),
            message: Some(message.wire(channel)),
        }))
    }

    async fn flush(
        &mut self,
        socket: &mut WebSocket,
        periodic: bool,
    ) -> std::result::Result<(), ()> {
        let mut removed = Vec::new();
        for (&channel, subscription) in &mut self.subscriptions {
            let snapshot = subscription
                .membership
                .snapshot(if periodic {
                    None
                } else {
                    subscription.seen_presence
                })
                .ok_or(())?;
            if !periodic && subscription.seen_revision == Some(snapshot.revision) {
                continue;
            }
            let delta = match store::read(
                &self.app.pool,
                &self.actor,
                channel,
                store::Page::Live {
                    after: subscription.cursor,
                    sessions: snapshot.sessions.as_deref(),
                },
            )
            .await
            {
                Ok(delta) => delta,
                Err(ApiError::NotFound) => {
                    send_error(socket, "", "subscription_revoked", false, Some(channel)).await?;
                    removed.push(channel);
                    continue;
                }
                Err(error) => {
                    send_error(socket, "", error_code(&error), true, None).await?;
                    return Err(());
                }
            };
            subscription.seen_presence = Some(snapshot.presence_revision);
            if let Some(online) = delta.online
                && subscription.online.as_ref() != Some(&online)
            {
                let user_ids = online.iter().map(Uuid::to_string).collect();
                send(
                    socket,
                    "",
                    None,
                    Payload::TextPresence(TextPresence {
                        channel_id: channel.to_string(),
                        user_ids,
                    }),
                )
                .await?;
                subscription.online = Some(online);
            }
            let more = delta.messages.len() > store::PAGE as usize;
            for message in delta.messages.into_iter().take(store::PAGE as usize) {
                let cursor = message.sequence;
                let event = message.wire(channel);
                let event_id = event.id.clone();
                send(
                    socket,
                    &event_id,
                    Some(cursor),
                    Payload::TextCreated(TextCreated {
                        message: Some(event),
                    }),
                )
                .await?;
                subscription.cursor = cursor;
            }
            if more {
                subscription.seen_revision = None;
                self.connection.wake.notify_one();
            } else {
                subscription.seen_revision = Some(snapshot.revision);
            }
        }
        for channel in removed {
            self.subscriptions.remove(&channel);
        }
        Ok(())
    }
}

fn error_code(error: &ApiError) -> &'static str {
    match error {
        ApiError::Invalid(code) | ApiError::Conflict(code) | ApiError::Rejected(_, code) => code,
        ApiError::Unauthorized => "unauthorized",
        ApiError::Forbidden | ApiError::NotFound => "not_found",
        ApiError::RateLimited => "rate_limited",
        ApiError::Busy | ApiError::Internal => "unavailable",
    }
}

async fn send_error(
    socket: &mut WebSocket,
    id: &str,
    code: &str,
    fatal: bool,
    channel: Option<Uuid>,
) -> std::result::Result<(), ()> {
    send(
        socket,
        id,
        None,
        Payload::RealtimeError(RealtimeError {
            code: code.into(),
            fatal,
            channel_id: channel.map(|id| id.to_string()),
        }),
    )
    .await
}

async fn send(
    socket: &mut WebSocket,
    id: &str,
    cursor: Option<i64>,
    payload: Payload,
) -> std::result::Result<(), ()> {
    let envelope = Envelope {
        protocol_major: PROTOCOL_MAJOR,
        message_id: id.into(),
        cursor: cursor.map(|value| value.to_string()),
        payload: Some(payload),
    };
    write(socket, Message::Binary(envelope.encode_to_vec().into())).await
}

async fn write(socket: &mut WebSocket, message: Message) -> std::result::Result<(), ()> {
    time::timeout(WRITE_TIMEOUT, socket.send(message))
        .await
        .map_err(|_| tracing::debug!("realtime write deadline exceeded"))?
        .map_err(|_| ())
}

struct Rate {
    budget: f64,
    updated: Instant,
}

impl Rate {
    fn new() -> Self {
        Self {
            budget: 40.0,
            updated: Instant::now(),
        }
    }

    fn allow(&mut self) -> bool {
        let now = Instant::now();
        self.budget =
            (self.budget + now.duration_since(self.updated).as_secs_f64() * 20.0).min(40.0);
        self.updated = now;
        if self.budget < 1.0 {
            return false;
        }
        self.budget -= 1.0;
        true
    }
}
