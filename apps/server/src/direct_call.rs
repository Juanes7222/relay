use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::HeaderMap,
    response::Response,
    routing::get,
};
use prost::Message as _;
use relay_protocol::v1::{
    DIRECT_RESUME_HEADER, DirectCallPeer, Envelope, MAX_REALTIME_BYTES, PROTOCOL_MAJOR,
    RealtimeError, ServerHello, envelope::Payload,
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
const RESUME_GRACE: Duration = Duration::from_secs(12);
const TRANSPORT_LOST: &str = "direct_call_disconnected";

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
    users: HashMap<Uuid, Occupant>,
    channels: HashMap<Uuid, Room>,
}

struct Occupant {
    channel: Uuid,
    session: Uuid,
    resume_id: Option<Uuid>,
    replacement: Option<mpsc::Sender<WebSocket>>,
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
    resume_id: Option<Uuid>,
    paired: oneshot::Receiver<Partner>,
    signals: mpsc::Receiver<Envelope>,
    closed: watch::Receiver<()>,
}

impl Hub {
    fn join(self: &Arc<Self>, room: Uuid, actor: &Actor, resumable: bool) -> Result<Seat> {
        let user = actor.user_id;
        let mut rooms = self.rooms.lock().map_err(|_| ApiError::Internal)?;
        if rooms.users.contains_key(&user) {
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
        let resume_id = resumable.then(Uuid::new_v4);
        rooms.users.insert(
            user,
            Occupant {
                channel: room,
                session: actor.session_id,
                resume_id,
                replacement: None,
            },
        );
        Ok(Seat {
            hub: self.clone(),
            room,
            generation,
            user,
            resume_id,
            paired,
            signals,
            closed,
        })
    }

    fn resume(&self, actor: &Actor, channel: Uuid, id: Uuid) -> Result<mpsc::Sender<WebSocket>> {
        let rooms = self.rooms.lock().map_err(|_| ApiError::Internal)?;
        let occupant = rooms
            .users
            .get(&actor.user_id)
            .filter(|occupant| {
                occupant.channel == channel
                    && occupant.session == actor.session_id
                    && occupant.resume_id == Some(id)
            })
            .ok_or(ApiError::NotFound)?;
        occupant
            .replacement
            .clone()
            .ok_or(ApiError::Conflict("direct_call_socket_active"))
    }
}

impl Seat {
    fn set_replacement(&self, replacement: Option<mpsc::Sender<WebSocket>>) -> SocketResult {
        let mut rooms = self.hub.rooms.lock().map_err(|_| TRANSPORT_LOST)?;
        let occupant = rooms.users.get_mut(&self.user).ok_or(TRANSPORT_LOST)?;
        occupant.replacement = replacement;
        Ok(())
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
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response> {
    if !authorized(&app, &actor, community, channel).await? {
        return Err(ApiError::NotFound);
    }
    let ws = ws
        .read_buffer_size(8192)
        .write_buffer_size(0)
        .max_write_buffer_size(MAX_REALTIME_BYTES * 2)
        .max_message_size(MAX_REALTIME_BYTES)
        .max_frame_size(MAX_REALTIME_BYTES);
    let resume = headers.get(DIRECT_RESUME_HEADER);
    if let Some(id) = resume.filter(|value| *value != "1") {
        let id = id
            .to_str()
            .ok()
            .and_then(|text| text.parse().ok())
            .ok_or(ApiError::Invalid("invalid_direct_resume"))?;
        let replacement = app.direct_calls.resume(&actor, channel, id)?;
        return Ok(ws.on_upgrade(move |socket| async move {
            let _ = replacement.try_send(socket);
        }));
    }
    let permit = app
        .direct_calls
        .sockets
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::Busy)?;
    let resumable = resume.is_some();
    Ok(ws.on_upgrade(move |mut socket| async move {
        let _permit = permit;
        let result = serve(&mut socket, &app, &actor, community, channel, resumable).await;
        if let Err(code) = result {
            let _ = send(
                &mut socket,
                &frame(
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
        .map_err(|_| TRANSPORT_LOST)?
        .map_err(|_| TRANSPORT_LOST)
}

async fn send(socket: &mut WebSocket, envelope: &Envelope) -> SocketResult {
    write(socket, Message::Binary(envelope.encode_to_vec().into())).await
}

async fn serve(
    socket: &mut WebSocket,
    app: &App,
    actor: &Actor,
    community: Uuid,
    channel: Uuid,
    resumable: bool,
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
        &frame(
            &hello.message_id,
            Payload::ServerHello(ServerHello {
                selected_protocol_major: PROTOCOL_MAJOR,
            }),
        ),
    )
    .await?;
    let seat = app
        .direct_calls
        .join(channel, actor, resumable)
        .map_err(|error| match error {
            ApiError::Conflict(code) => code,
            _ => "direct_call_unavailable",
        })?;
    signal(
        socket,
        Access {
            app,
            actor,
            community,
            channel,
        },
        seat,
    )
    .await
}

struct Access<'a> {
    app: &'a App,
    actor: &'a Actor,
    community: Uuid,
    channel: Uuid,
}

impl Access<'_> {
    async fn check(&self) -> SocketResult {
        match time::timeout(
            WRITE_TIMEOUT,
            authorized(self.app, self.actor, self.community, self.channel),
        )
        .await
        {
            Ok(Ok(true)) => Ok(()),
            _ => Err("direct_call_access_ended"),
        }
    }
}

async fn signal(socket: &mut WebSocket, permissions: Access<'_>, mut seat: Seat) -> SocketResult {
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
        let mut pending = [None, None];
        let result = tokio::select! {
            _ = seat.closed.changed() => return Err("direct_peer_left"),
            next = &mut seat.paired, if partner.is_none() => {
                let next = next.map_err(|_| "direct_peer_left")?;
                send(socket, &frame("", Payload::DirectCallPeer(DirectCallPeer {
                    local_user_id: seat.user.to_string(), peer_user_id: next.user.to_string(), offerer: next.offerer,
                    resume_id: seat.resume_id.map(|id| id.to_string()),
                }))).await?;
                partner = Some(next);
                Ok(())
            }
            Some(signal) = seat.signals.recv(), if partner.is_some() => {
                let sent = send(socket, &signal).await;
                if sent.is_ok() {
                    remote_sdp |= matches!(signal.payload, Some(Payload::VoiceOffer(_) | Payload::VoiceAnswer(_)));
                } else {
                    retain_update(&mut pending, signal);
                }
                sent
            }
            _ = access.tick() => permissions.check().await,
            _ = heartbeat.tick() => {
                if pong_pending {
                    Err(TRANSPORT_LOST)
                } else {
                    pong_pending = true;
                    write(socket, Message::Ping(b"direct-call".as_slice().into())).await
                }
            }
            next = socket.recv() => {
                if rate_window.elapsed() >= Duration::from_secs(1) {
                    rate_window = Instant::now();
                    frames = 0;
                }
                frames += 1;
                if frames > 32 { return Err("rate_limited"); }
                match next {
                    Some(Ok(Message::Pong(bytes))) if bytes.as_ref() == b"direct-call" => { pong_pending = false; Ok(()) }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => Ok(()),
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
                        peer.inbox.try_send(signal).map_err(|_| "direct_peer_unavailable")
                    }
                    Some(Ok(Message::Close(_))) => return Ok(()),
                    Some(Ok(_)) => return Err("invalid_direct_signal"),
                    Some(Err(_)) | None => Err(TRANSPORT_LOST),
                }
            }
        };
        if result == Err(TRANSPORT_LOST) && local_sdp && remote_sdp && seat.resume_id.is_some() {
            *socket = resume_socket(&mut seat, &permissions, &mut access, pending).await?;
            pong_pending = false;
            heartbeat.reset();
        } else {
            result?;
        }
    }
}

type PendingUpdates = [Option<Envelope>; 2];

fn retain_update(pending: &mut PendingUpdates, signal: Envelope) {
    match signal.payload {
        Some(Payload::VoiceAudioState(_)) => pending[0] = Some(signal),
        Some(Payload::VideoIntent(_)) => pending[1] = Some(signal),
        _ => {}
    }
}

async fn resume_socket(
    seat: &mut Seat,
    permissions: &Access<'_>,
    access: &mut time::Interval,
    mut pending: PendingUpdates,
) -> SocketResult<WebSocket> {
    let (replacement, mut replacements) = mpsc::channel(1);
    seat.set_replacement(Some(replacement))?;
    let resumed = time::timeout(RESUME_GRACE, async {
        loop {
            tokio::select! {
                _ = seat.closed.changed() => return Err("direct_peer_left"),
                _ = access.tick() => permissions.check().await?,
                Some(signal) = seat.signals.recv() => retain_update(&mut pending, signal),
                Some(mut socket) = replacements.recv() => {
                    permissions.check().await?;
                    send(&mut socket, &frame("resume", Payload::ServerHello(ServerHello {
                        selected_protocol_major: PROTOCOL_MAJOR,
                    }))).await?;
                    for update in pending.iter().flatten() {
                        send(&mut socket, update).await?;
                    }
                    return Ok(socket);
                }
            }
        }
    })
    .await;
    seat.set_replacement(None)?;
    resumed.map_err(|_| TRANSPORT_LOST)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_requires_the_original_session_channel_and_seat() {
        let hub = Arc::new(Hub::default());
        let actor = Actor {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
        };
        let other_session = Actor {
            user_id: actor.user_id,
            session_id: Uuid::new_v4(),
        };
        let channel = Uuid::new_v4();
        let seat = hub.join(channel, &actor, true).unwrap();
        let id = seat.resume_id.unwrap();
        assert!(matches!(
            hub.resume(&actor, channel, id),
            Err(ApiError::Conflict(_))
        ));
        let (replacement, _receiver) = mpsc::channel(1);
        seat.set_replacement(Some(replacement)).unwrap();
        assert!(hub.resume(&actor, channel, id).is_ok());
        assert!(matches!(
            hub.resume(&other_session, channel, id),
            Err(ApiError::NotFound)
        ));
        assert!(matches!(
            hub.resume(&actor, Uuid::new_v4(), id),
            Err(ApiError::NotFound)
        ));
        assert!(matches!(
            hub.resume(&actor, channel, Uuid::new_v4()),
            Err(ApiError::NotFound)
        ));
        drop(seat);
        assert!(matches!(
            hub.resume(&actor, channel, id),
            Err(ApiError::NotFound)
        ));
    }
}
