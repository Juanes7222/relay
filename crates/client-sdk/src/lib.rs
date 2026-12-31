//! Headless client for Relay's authenticated realtime control endpoint.

pub mod control;
pub mod federation;

use std::{
    collections::{HashMap, VecDeque},
    net::IpAddr,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use futures_util::{SinkExt, StreamExt};
use prost::Message as _;
use relay_protocol::v1::{
    ClientHello, CreateText, Envelope, InvokeSlashCommand, MAX_REALTIME_BYTES, MAX_TEXT_BYTES,
    PROTOCOL_MAJOR, ReadTextHistory, SubscribeText, UnsubscribeText, envelope::Payload,
};
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
    time::{self, Instant},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{
        Message, client::IntoClientRequest, error::Error as SocketError,
        handshake::client::Request, http, protocol::WebSocketConfig,
    },
};
use uuid::Uuid;

const PENDING_LIMIT: usize = 12;
const SUBSCRIPTION_LIMIT: usize = 8;
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(35);
type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Connecting,
    Ready,
    Reconnecting,
    AuthenticationRequired,
    UnsupportedProtocol,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SubmitError {
    Full,
    Closed,
    TextTooLarge,
}

pub struct Client {
    commands: mpsc::Sender<Envelope>,
    incoming: mpsc::Receiver<Envelope>,
    status: watch::Receiver<Status>,
    worker: JoinHandle<()>,
}

impl Client {
    /// Start a worker for the full realtime endpoint URL. Plain WebSockets are allowed on loopback.
    pub fn start(endpoint: &str, token: &str) -> Result<Self> {
        control::initialize_tls();
        let uri = endpoint
            .parse::<http::Uri>()
            .context("invalid realtime endpoint")?;
        let host = uri.host().context("missing realtime host")?;
        let loopback = host.eq_ignore_ascii_case("localhost")
            || host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback());
        ensure!(
            uri.scheme_str() == Some("wss") || (uri.scheme_str() == Some("ws") && loopback),
            "the realtime endpoint requires WSS outside loopback"
        );
        ensure!(
            uri.authority()
                .is_some_and(|part| !part.as_str().contains('@')),
            "invalid realtime authority"
        );
        let mut authorization = http::HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| anyhow::anyhow!("invalid bearer credential"))?;
        authorization.set_sensitive(true);
        let (commands, outgoing) = mpsc::channel(32);
        let (incoming, events) = mpsc::channel(64);
        let (state, status) = watch::channel(Status::Connecting);
        let task = Worker {
            endpoint: endpoint.to_owned(),
            authorization,
            outgoing,
            incoming,
            state,
            pending: VecDeque::new(),
            subscriptions: HashMap::new(),
        };
        let worker = tokio::runtime::Handle::try_current()
            .context("start the realtime client inside a Tokio runtime")?
            .spawn(task.run());
        Ok(Self {
            commands,
            incoming: events,
            status,
            worker,
        })
    }

    pub fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }

    pub async fn recv(&mut self) -> Option<Envelope> {
        self.incoming.recv().await
    }

    pub fn subscribe(&self, channel: Uuid, after: Option<u64>) -> Result<Uuid, SubmitError> {
        self.submit(Payload::SubscribeText(SubscribeText {
            channel_id: channel.to_string(),
            after,
        }))
    }

    pub fn unsubscribe(&self, channel: Uuid) -> Result<Uuid, SubmitError> {
        self.submit(Payload::UnsubscribeText(UnsubscribeText {
            channel_id: channel.to_string(),
        }))
    }

    pub fn history(
        &self,
        channel: Uuid,
        before: Option<u64>,
        limit: u32,
    ) -> Result<Uuid, SubmitError> {
        self.submit(Payload::ReadTextHistory(ReadTextHistory {
            channel_id: channel.to_string(),
            before,
            limit,
        }))
    }

    /// Reuse the same key and text when retrying an operation from persistent client storage.
    pub fn create(&self, channel: Uuid, key: Uuid, text: String) -> Result<Uuid, SubmitError> {
        self.create_reply(channel, key, text, None)
    }

    pub fn create_reply(
        &self,
        channel: Uuid,
        key: Uuid,
        text: String,
        reply_to: Option<u64>,
    ) -> Result<Uuid, SubmitError> {
        if text.len() > MAX_TEXT_BYTES {
            return Err(SubmitError::TextTooLarge);
        }
        let message = CreateText {
            channel_id: channel.to_string(),
            client_message_id: key.to_string(),
            text,
        };
        self.submit(if let Some(reply_to) = reply_to {
            Payload::CreateTextReply(relay_protocol::v1::CreateTextReply {
                message: Some(message),
                reply_to,
            })
        } else {
            Payload::CreateText(message)
        })
    }

    /// Submit a slash command from the channel's catalog. Retry with the same key and argument.
    pub fn invoke_slash(
        &self,
        channel: Uuid,
        key: Uuid,
        name: String,
        argument: String,
    ) -> Result<Uuid, SubmitError> {
        if name.len() > 32 || argument.len() > relay_protocol::control::MAX_SLASH_ARGUMENT_BYTES {
            return Err(SubmitError::TextTooLarge);
        }
        self.submit(Payload::InvokeSlashCommand(InvokeSlashCommand {
            channel_id: channel.to_string(),
            client_message_id: key.to_string(),
            name,
            argument,
        }))
    }

    fn submit(&self, payload: Payload) -> Result<Uuid, SubmitError> {
        let id = Uuid::new_v4();
        self.commands
            .try_send(envelope(id, payload))
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => SubmitError::Full,
                mpsc::error::TrySendError::Closed(_) => SubmitError::Closed,
            })?;
        Ok(id)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

struct Worker {
    endpoint: String,
    authorization: http::HeaderValue,
    outgoing: mpsc::Receiver<Envelope>,
    incoming: mpsc::Sender<Envelope>,
    state: watch::Sender<Status>,
    pending: VecDeque<Envelope>,
    subscriptions: HashMap<Uuid, u64>,
}

enum Motion {
    Retry,
    Stop(Status),
    Closed,
}

impl Worker {
    async fn run(mut self) {
        let mut attempts = 0;
        loop {
            let motion = match self.connect().await {
                Ok(mut socket) => {
                    let started = Instant::now();
                    let motion = self.exchange(&mut socket).await;
                    if started.elapsed() >= Duration::from_secs(20) {
                        attempts = 0;
                    }
                    motion
                }
                Err(motion) => motion,
            };
            match motion {
                Motion::Closed => return,
                Motion::Stop(status) => {
                    self.state.send_replace(status);
                    return;
                }
                Motion::Retry => {
                    self.state.send_replace(Status::Reconnecting);
                    let cap = (250u64 << attempts.min(7)).min(30_000);
                    attempts += 1;
                    let delay = Duration::from_millis(rand::random_range(0..=cap));
                    time::sleep(delay).await;
                }
            }
        }
    }

    fn request(&self) -> Result<Request> {
        let mut request = self.endpoint.as_str().into_client_request()?;
        request
            .headers_mut()
            .insert(http::header::AUTHORIZATION, self.authorization.clone());
        Ok(request)
    }

    async fn connect(&self) -> Result<Socket, Motion> {
        let request = self
            .request()
            .map_err(|_| Motion::Stop(Status::UnsupportedProtocol))?;
        let config = WebSocketConfig::default()
            .read_buffer_size(8192)
            .write_buffer_size(8192)
            .max_write_buffer_size(2 * MAX_REALTIME_BYTES)
            .max_message_size(Some(MAX_REALTIME_BYTES))
            .max_frame_size(Some(MAX_REALTIME_BYTES));
        let mut socket = match time::timeout(
            IO_TIMEOUT,
            connect_async_with_config(request, Some(config), true),
        )
        .await
        {
            Ok(Ok((socket, _))) => socket,
            Ok(Err(SocketError::Http(response)))
                if matches!(response.status().as_u16(), 401 | 403) =>
            {
                return Err(Motion::Stop(Status::AuthenticationRequired));
            }
            Ok(Err(SocketError::Http(response)))
                if response.status().is_client_error() && response.status() != 429 =>
            {
                return Err(Motion::Stop(Status::UnsupportedProtocol));
            }
            _ => return Err(Motion::Retry),
        };
        let id = Uuid::new_v4();
        let hello = envelope(
            id,
            Payload::ClientHello(ClientHello {
                supported_protocol_majors: vec![PROTOCOL_MAJOR],
            }),
        );
        send(&mut socket, &hello).await?;
        let frame = time::timeout(IO_TIMEOUT, socket.next())
            .await
            .map_err(|_| Motion::Retry)?;
        let Some(Ok(Message::Binary(bytes))) = frame else {
            return Err(Motion::Retry);
        };
        let reply =
            Envelope::decode(bytes).map_err(|_| Motion::Stop(Status::UnsupportedProtocol))?;
        if reply.protocol_major == PROTOCOL_MAJOR
            && reply.message_id == id.to_string()
            && matches!(reply.payload, Some(Payload::ServerHello(hello)) if hello.selected_protocol_major == PROTOCOL_MAJOR)
        {
            Ok(socket)
        } else {
            Err(Motion::Stop(Status::UnsupportedProtocol))
        }
    }

    async fn exchange(&mut self, socket: &mut Socket) -> Motion {
        let mut restoring = HashMap::with_capacity(SUBSCRIPTION_LIMIT);
        for (&channel, &cursor) in &self.subscriptions {
            let id = Uuid::new_v4();
            let request = envelope(
                id,
                Payload::SubscribeText(SubscribeText {
                    channel_id: channel.to_string(),
                    after: Some(cursor),
                }),
            );
            restoring.insert(request.message_id.clone(), channel);
            if let Err(motion) = send(socket, &request).await {
                return motion;
            }
        }
        if !self.pending.is_empty()
            && let Err(motion) = send_frames(socket, self.pending.iter()).await
        {
            return motion;
        }
        self.state.send_replace(Status::Ready);
        loop {
            tokio::select! {
                command = self.outgoing.recv(), if self.pending.len() < PENDING_LIMIT => {
                    let Some(command) = command else { return Motion::Closed };
                    let start = self.pending.len();
                    self.pending.push_back(command);
                    // Drain only ready commands. Keep every request for retry
                    // even if the connection fails midway through the flush.
                    while self.pending.len() < PENDING_LIMIT {
                        let Ok(next) = self.outgoing.try_recv() else { break };
                        self.pending.push_back(next);
                    }
                    if let Err(motion) = send_frames(socket, self.pending.range(start..)).await {
                        return motion;
                    }
                }
                frame = time::timeout(READ_TIMEOUT, socket.next()) => {
                    match frame {
                        Ok(Some(Ok(Message::Binary(bytes)))) => {
                            let Ok(event) = Envelope::decode(bytes) else { return Motion::Stop(Status::UnsupportedProtocol) };
                            if let Err(motion) = self.event(event, &mut restoring).await {
                                return motion;
                            }
                        }
                        Ok(Some(Ok(Message::Ping(_)))) => {
                            if !matches!(time::timeout(IO_TIMEOUT, socket.flush()).await, Ok(Ok(()))) {
                                return Motion::Retry;
                            }
                        }
                        Ok(Some(Ok(Message::Pong(_)))) => {}
                        _ => return Motion::Retry,
                    }
                }
            }
        }
    }

    async fn event(
        &mut self,
        event: Envelope,
        restoring: &mut HashMap<String, Uuid>,
    ) -> Result<(), Motion> {
        if event.protocol_major != PROTOCOL_MAJOR {
            return Err(Motion::Stop(Status::UnsupportedProtocol));
        }
        let mut checkpoint = None;
        let mut removal = None;
        let mut lifecycle = None;
        let request_id = event.message_id.clone();
        match &event.payload {
            Some(Payload::TextCreated(item)) => {
                let Some(item) = &item.message else {
                    return Err(Motion::Stop(Status::UnsupportedProtocol));
                };
                let channel: Uuid = item
                    .channel_id
                    .parse()
                    .map_err(|_| Motion::Stop(Status::UnsupportedProtocol))?;
                let Some(&last) = self.subscriptions.get(&channel) else {
                    return Ok(());
                };
                if item.sequence <= last {
                    return Ok(());
                }
                if last.checked_add(1) != Some(item.sequence) {
                    return Err(Motion::Retry);
                }
                checkpoint = Some((channel, item.sequence));
            }
            Some(Payload::TextSubscription(item)) => {
                let channel: Uuid = item
                    .channel_id
                    .parse()
                    .map_err(|_| Motion::Stop(Status::UnsupportedProtocol))?;
                if item.active {
                    checkpoint = Some((channel, item.cursor));
                } else {
                    removal = Some(channel);
                }
            }
            Some(Payload::RealtimeError(error)) => {
                removal = error.channel_id.as_ref().and_then(|id| id.parse().ok());
                if matches!(error.code.as_str(), "not_found" | "invalid_cursor") {
                    removal = removal.or_else(|| restoring.get(&request_id).copied());
                }
                if error.fatal {
                    lifecycle = Some(match error.code.as_str() {
                        "unauthorized" => Motion::Stop(Status::AuthenticationRequired),
                        "unsupported_protocol" | "malformed_envelope" | "invalid_envelope" => {
                            Motion::Stop(Status::UnsupportedProtocol)
                        }
                        _ => Motion::Retry,
                    });
                }
            }
            None => return Ok(()),
            _ => {}
        }
        self.incoming
            .send(event)
            .await
            .map_err(|_| Motion::Closed)?;
        if let Some((channel, cursor)) = checkpoint {
            self.subscriptions.insert(channel, cursor);
        }
        if let Some(channel) = removal {
            self.subscriptions.remove(&channel);
        }
        restoring.remove(&request_id);
        if let Some(motion) = lifecycle {
            return Err(motion);
        }
        self.pending
            .retain(|request| request.message_id != request_id);
        Ok(())
    }
}

fn envelope(id: Uuid, payload: Payload) -> Envelope {
    Envelope {
        protocol_major: PROTOCOL_MAJOR,
        message_id: id.to_string(),
        cursor: None,
        payload: Some(payload),
    }
}

async fn send(socket: &mut Socket, request: &Envelope) -> Result<(), Motion> {
    send_frames(socket, std::iter::once(request)).await
}

async fn send_frames<'a>(
    socket: &mut Socket,
    requests: impl Iterator<Item = &'a Envelope>,
) -> Result<(), Motion> {
    let write = async {
        for request in requests {
            socket
                .feed(Message::Binary(request.encode_to_vec().into()))
                .await?;
        }
        socket.flush().await
    };
    match time::timeout(IO_TIMEOUT, write).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(Motion::Retry),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use relay_protocol::v1::{RealtimeError, TextCreated, TextMessage};

    #[tokio::test]
    async fn temporary_server_failure_keeps_an_unacknowledged_message_for_replay() {
        let (_, outgoing) = mpsc::channel(1);
        let (incoming, mut events) = mpsc::channel(1);
        let (state, _) = watch::channel(Status::Ready);
        let request = envelope(
            Uuid::new_v4(),
            Payload::CreateText(CreateText {
                channel_id: Uuid::new_v4().to_string(),
                client_message_id: Uuid::new_v4().to_string(),
                text: "One draft".into(),
            }),
        );
        let mut worker = Worker {
            endpoint: String::new(),
            authorization: http::HeaderValue::from_static("Bearer test"),
            outgoing,
            incoming,
            state,
            pending: VecDeque::from([request.clone()]),
            subscriptions: HashMap::new(),
        };
        let error = Envelope {
            message_id: request.message_id.clone(),
            protocol_major: PROTOCOL_MAJOR,
            cursor: None,
            payload: Some(Payload::RealtimeError(RealtimeError {
                code: "unavailable".into(),
                fatal: true,
                channel_id: None,
            })),
        };
        assert!(matches!(
            worker.event(error.clone(), &mut HashMap::new()).await,
            Err(Motion::Retry)
        ));
        assert_eq!(events.try_recv(), Ok(error));
        assert_eq!(worker.pending.pop_front(), Some(request));
    }

    #[tokio::test]
    async fn duplicate_delivery_and_gaps_preserve_the_last_applied_cursor() {
        let channel = Uuid::new_v4();
        let (_, outgoing) = mpsc::channel(1);
        let (incoming, mut events) = mpsc::channel(4);
        let (state, _) = watch::channel(Status::Ready);
        let mut worker = Worker {
            endpoint: String::new(),
            authorization: http::HeaderValue::from_static("Bearer test"),
            outgoing,
            incoming,
            state,
            pending: VecDeque::new(),
            subscriptions: HashMap::from([(channel, 0)]),
        };
        let mut restoring = HashMap::new();
        let created = |sequence| {
            envelope(
                Uuid::new_v4(),
                Payload::TextCreated(TextCreated {
                    message: Some(TextMessage {
                        channel_id: channel.to_string(),
                        sequence,
                        ..TextMessage::default()
                    }),
                }),
            )
        };
        assert!(worker.event(created(1), &mut restoring).await.is_ok());
        assert!(worker.event(created(1), &mut restoring).await.is_ok());
        assert!(matches!(
            worker.event(created(3), &mut restoring).await,
            Err(Motion::Retry)
        ));
        assert_eq!(worker.subscriptions[&channel], 1);
        assert!(events.try_recv().is_ok());
        assert!(matches!(
            events.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        assert!(worker.event(created(2), &mut restoring).await.is_ok());
        assert_eq!(worker.subscriptions[&channel], 2);
    }
}
