use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    sync::{Arc, Mutex},
    time::Duration,
};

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
    DirectCallPeer, Envelope, MAX_REALTIME_BYTES, PROTOCOL_MAJOR, RealtimeError, ServerHello,
    envelope::Payload,
};
use tokio::{
    sync::{Semaphore, mpsc, oneshot, watch},
    time::{self, Instant},
};
use uuid::Uuid;

use crate::{
    api::{App, Ids},
    domain::ChannelKind,
    error::{ApiError, Result},
    identity::Actor,
};

const ACCESS_INTERVAL: Duration = Duration::from_secs(2);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) struct Hub {
    sockets: Arc<Semaphore>,
    rooms: Mutex<Rooms>,
}

impl Default for Hub {
    fn default() -> Self {
        Self {
            sockets: Arc::new(Semaphore::new(96)),
            rooms: Mutex::default(),
        }
    }
}

#[derive(Default)]
struct Rooms {
    users: HashSet<Uuid>,
    channels: HashMap<Uuid, Room>,
}

struct Room {
    generation: Uuid,
    waiting: Option<Waiting>,
    closed: watch::Sender<()>,
}

struct Waiting {
    user: Uuid,
    ready: oneshot::Sender<Partner>,
    inbox: mpsc::Sender<Envelope>,
}

struct Partner {
    user: Uuid,
    offerer: bool,
    inbox: mpsc::Sender<Envelope>,
}

struct Seat {
    hub: Arc<Hub>,
    room: Uuid,
    generation: Uuid,
    user: Uuid,
    paired: oneshot::Receiver<Partner>,
    signals: mpsc::Receiver<Envelope>,
    closed: watch::Receiver<()>,
}

impl Hub {
    fn join(self: &Arc<Self>, room: Uuid, user: Uuid) -> Result<Seat> {
        let mut rooms = self.rooms.lock().map_err(|_| ApiError::Internal)?;
        if rooms.users.contains(&user) {
            return Err(ApiError::Conflict("direct_call_already_joined"));
        }
        let (inbox, signals) = mpsc::channel(8);
        let (ready, paired) = oneshot::channel();
        let (generation, closed) = match rooms.channels.entry(room) {
            Entry::Vacant(entry) => {
                let (closed, closure) = watch::channel(());
                let generation = Uuid::new_v4();
                entry.insert(Room {
                    generation,
                    waiting: Some(Waiting { user, ready, inbox }),
                    closed,
                });
                (generation, closure)
            }
            Entry::Occupied(mut entry) => {
                let first = entry
                    .get_mut()
                    .waiting
                    .take()
                    .ok_or(ApiError::Conflict("direct_call_full"))?;
                if first
                    .ready
                    .send(Partner {
                        user,
                        offerer: true,
                        inbox,
                    })
                    .is_err()
                {
                    entry.remove();
                    return Err(ApiError::Busy);
                }
                let _ = ready.send(Partner {
                    user: first.user,
                    offerer: false,
                    inbox: first.inbox,
                });
                (entry.get().generation, entry.get().closed.subscribe())
            }
        };
        rooms.users.insert(user);
        Ok(Seat {
            hub: self.clone(),
            room,
            generation,
            user,
            paired,
            signals,
            closed,
        })
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        if let Ok(mut rooms) = self.hub.rooms.lock() {
            rooms.users.remove(&self.user);
            if rooms
                .channels
                .get(&self.room)
                .is_some_and(|room| room.generation == self.generation)
            {
                rooms.channels.remove(&self.room);
            }
        }
    }
}

pub(crate) fn routes() -> Router<App> {
    Router::new().route(
        "/communities/{community}/channels/{channel}/direct-call",
        get(upgrade),
    )
}

async fn upgrade(
    State(app): State<App>,
    actor: Actor,
    Ids((community, channel)): Ids<(Uuid, Uuid)>,
    ws: WebSocketUpgrade,
) -> Result<Response> {
    let permit = app
        .direct_calls
        .sockets
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::Busy)?;
    if !authorized(&app, &actor, community, channel).await? {
        return Err(ApiError::NotFound);
    }
    Ok(ws
        .read_buffer_size(8192)
        .write_buffer_size(0)
        .max_write_buffer_size(MAX_REALTIME_BYTES * 2)
        .max_message_size(MAX_REALTIME_BYTES)
        .max_frame_size(MAX_REALTIME_BYTES)
        .on_upgrade(move |mut socket| async move {
            let _permit = permit;
            let result = serve(&mut socket, &app, &actor, community, channel).await;
            if let Err(code) = result {
                let _ = send(
                    &mut socket,
                    frame(
                        "",
                        Payload::RealtimeError(RealtimeError {
                            code: code.into(),
                            fatal: true,
                            channel_id: None,
                        }),
                    ),
                )
                .await;
            }
            let _ = write(&mut socket, Message::Close(None)).await;
        }))
}

async fn authorized(app: &App, actor: &Actor, community: Uuid, channel: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM relay.sessions s
         JOIN relay.memberships m ON m.user_id = s.user_id
         JOIN relay.channels c ON c.community_id = m.community_id
         WHERE s.id = $1 AND s.user_id = $2 AND s.expires_at > now()
           AND c.community_id = $3 AND c.id = $4 AND c.kind = $5 AND c.minimum_role <= m.role)",
    )
    .bind(actor.session_id)
    .bind(actor.user_id)
    .bind(community)
    .bind(channel)
    .bind(ChannelKind::Voice)
    .fetch_one(&app.pool)
    .await?)
}

type SocketResult<T = ()> = std::result::Result<T, &'static str>;

fn frame(id: &str, payload: Payload) -> Envelope {
    Envelope {
        protocol_major: PROTOCOL_MAJOR,
        message_id: id.into(),
        cursor: None,
        payload: Some(payload),
    }
}

fn read(bytes: axum::body::Bytes) -> SocketResult<Envelope> {
    let envelope = Envelope::decode(bytes).map_err(|_| "invalid_direct_signal")?;
    if envelope.protocol_major != PROTOCOL_MAJOR
        || envelope.message_id.len() > 64
        || envelope.cursor.is_some()
    {
        return Err("invalid_direct_signal");
    }
    Ok(envelope)
}

async fn write(socket: &mut WebSocket, message: Message) -> SocketResult {
    time::timeout(WRITE_TIMEOUT, socket.send(message))
        .await
        .map_err(|_| "direct_call_disconnected")?
        .map_err(|_| "direct_call_disconnected")
}

async fn send(socket: &mut WebSocket, envelope: Envelope) -> SocketResult {
    write(socket, Message::Binary(envelope.encode_to_vec().into())).await
}

async fn serve(
    socket: &mut WebSocket,
    app: &App,
    actor: &Actor,
    community: Uuid,
    channel: Uuid,
) -> SocketResult {
    let Ok(Some(Ok(Message::Binary(bytes)))) =
        time::timeout(Duration::from_secs(5), socket.recv()).await
    else {
        return Err("expected_client_hello");
    };
    let hello = read(bytes)?;
    if !matches!(hello.payload, Some(Payload::ClientHello(hello)) if hello.supported_protocol_majors.contains(&PROTOCOL_MAJOR))
    {
        return Err("unsupported_protocol");
    }
    send(
        socket,
        frame(
            &hello.message_id,
            Payload::ServerHello(ServerHello {
                selected_protocol_major: PROTOCOL_MAJOR,
            }),
        ),
    )
    .await?;
    let seat = app
        .direct_calls
        .join(channel, actor.user_id)
        .map_err(|error| match error {
            ApiError::Conflict(code) => code,
            _ => "direct_call_unavailable",
        })?;
    signal(socket, app, actor, community, channel, seat).await
}

async fn signal(
    socket: &mut WebSocket,
    app: &App,
    actor: &Actor,
    community: Uuid,
    channel: Uuid,
    mut seat: Seat,
) -> SocketResult {
    let mut access = time::interval(ACCESS_INTERVAL);
    access.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    let mut heartbeat = time::interval_at(Instant::now() + HEARTBEAT_INTERVAL, HEARTBEAT_INTERVAL);
    heartbeat.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    let mut pong_pending = false;
    let mut partner = None;
    let mut local_sdp = false;
    let mut remote_sdp = false;
    let mut rate_window = Instant::now();
    let mut frames = 0;
    loop {
        tokio::select! {
            _ = seat.closed.changed() => return Err("direct_peer_left"),
            next = &mut seat.paired, if partner.is_none() => {
                let next = next.map_err(|_| "direct_peer_left")?;
                send(socket, frame("", Payload::DirectCallPeer(DirectCallPeer {
                    local_user_id: actor.user_id.to_string(), peer_user_id: next.user.to_string(), offerer: next.offerer,
                }))).await?;
                partner = Some(next);
            }
            Some(signal) = seat.signals.recv(), if partner.is_some() => {
                remote_sdp |= matches!(signal.payload, Some(Payload::VoiceOffer(_) | Payload::VoiceAnswer(_)));
                send(socket, signal).await?;
            }
            _ = access.tick() => {
                if !matches!(time::timeout(WRITE_TIMEOUT, authorized(app, actor, community, channel)).await, Ok(Ok(true))) {
                    return Err("direct_call_access_ended");
                }
            }
            _ = heartbeat.tick() => {
                if pong_pending { return Err("direct_call_disconnected"); }
                write(socket, Message::Ping(b"direct-call".as_slice().into())).await?;
                pong_pending = true;
            }
            next = socket.recv() => {
                if rate_window.elapsed() >= Duration::from_secs(1) {
                    rate_window = Instant::now();
                    frames = 0;
                }
                frames += 1;
                if frames > 32 { return Err("rate_limited"); }
                match next {
                    Some(Ok(Message::Pong(bytes))) if bytes.as_ref() == b"direct-call" => pong_pending = false,
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Binary(bytes))) => {
                        let signal = read(bytes)?;
                        let peer = partner.as_ref().ok_or("invalid_direct_signal")?;
                        match &signal.payload {
                            Some(Payload::VoiceOffer(offer)) if peer.offerer && !local_sdp && signal.message_id == "direct" && !offer.sdp.is_empty() => local_sdp = true,
                            Some(Payload::VoiceAnswer(answer)) if !peer.offerer && !local_sdp && remote_sdp && signal.message_id == "direct" && !answer.sdp.is_empty() => local_sdp = true,
                            Some(Payload::VoiceAudioState(_)) if local_sdp && remote_sdp => {},
                            Some(Payload::VideoIntent(intent)) if local_sdp && remote_sdp && intent.subscriptions.len() <= 2 => {},
                            _ => return Err("invalid_direct_signal"),
                        }
                        peer.inbox.try_send(signal).map_err(|_| "direct_peer_unavailable")?;
                    }
                    _ => return Ok(()),
                }
            }
        }
    }
}
