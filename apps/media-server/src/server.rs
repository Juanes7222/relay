use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, ensure};
use axum::{
    Router,
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header::AUTHORIZATION},
    response::{IntoResponse, Response},
    routing::get,
};
use relay_protocol::v1::{
    PROTOCOL_MAJOR, ServerHello, VoiceAudioState, VoiceOffer, VoiceRoster, envelope::Payload,
};
use rtc::{
    peer_connection::configuration::RTCOfferOptions,
    rtp::{header::Header, packet::Packet},
    rtp_transceiver::{
        RTCRtpTransceiverDirection, RTCRtpTransceiverInit, rtp_sender::RtpCodecKind,
    },
};
use subtle::ConstantTimeEq;
use tokio::{
    sync::{Semaphore, broadcast, mpsc, watch},
    task::{JoinHandle, JoinSet},
};
use uuid::Uuid;
use webrtc::{
    media_stream::{
        track_local::{TrackLocal, static_rtp::TrackLocalStaticRTP},
        track_remote::{TrackRemote, TrackRemoteEvent},
    },
    peer_connection::{PeerConnection, RTCPeerConnectionState, RTCSessionDescription},
    rtp_transceiver::RtpSender,
};

use crate::{
    admission::{AdmissionError, NodeAuthorizer},
    signaling::{MAX_SIGNAL_BYTES, RESUME_HEADER, ROSTER_HEADER, VIDEO_HEADER, decode, encode},
    transport::{
        MediaNetwork, NEGOTIATION_TIMEOUT, OPUS_PAYLOAD, PeerEvents, audio_track, create_peer,
        local_sdp,
    },
    video::{SHARE_AUDIO_UPLINK, SourceKind},
};

mod video;

const MAX_PARTICIPANTS: usize = 12;
const MAX_CONNECTIONS: usize = 48;
const MAX_TRANSCEIVERS_PER_SESSION: usize = 48;
const MAX_UPLINK_PACKETS_PER_SECOND: u32 = 100;
const MEDIA_QUEUE: usize = 4;
const MAX_PACKET_AGE: Duration = Duration::from_millis(60);

struct Room {
    members: HashMap<u64, Source>,
    changes: watch::Sender<()>,
}

impl Default for Room {
    fn default() -> Self {
        Self {
            members: HashMap::new(),
            changes: watch::channel(()).0,
        }
    }
}

#[derive(Clone)]
struct Source {
    user: Option<Uuid>,
    audio: VoiceAudioState,
    packets: broadcast::Sender<ForwardedPacket>,
    resume: Option<(Uuid, mpsc::Sender<WebSocket>)>,
    video: video::MemberVideo,
}

enum Authority {
    Development(String),
    Accounts(NodeAuthorizer),
}

struct Lease {
    grant: relay_protocol::control::VoiceGrantCheck,
    identity: relay_protocol::control::VoiceAuthorization,
}

#[derive(Clone)]
struct ForwardedPacket {
    arriving: Instant,
    packet: Packet,
}

pub struct Sfu {
    authorization: Authority,
    network: Box<dyn Fn() -> MediaNetwork + Send + Sync>,
    permits: Arc<Semaphore>,
    rooms: Mutex<HashMap<String, Room>>,
    stopping: watch::Sender<bool>,
    next_id: AtomicU64,
    received: AtomicU64,
    forwarded: AtomicU64,
    dropped: AtomicU64,
    rejected: AtomicU64,
}

#[derive(Debug)]
pub struct SfuStats {
    pub rooms: usize,
    pub participants: usize,
    pub received_packets: u64,
    pub forwarded_packets: u64,
    pub egress_drops: u64,
    pub ingress_drops: u64,
}

impl Sfu {
    pub fn new(token: &str, network: MediaNetwork) -> Result<Arc<Self>> {
        ensure!(
            token.len() >= 24 && token.bytes().all(|b| b.is_ascii_graphic()),
            "RELAY_MEDIA_TOKEN must have at least 24 visible ASCII characters"
        );
        Ok(Self::with_authority(
            Authority::Development(format!("Bearer {token}")),
            move || network.clone(),
        ))
    }

    pub fn authenticated(authorizer: NodeAuthorizer, network: MediaNetwork) -> Arc<Self> {
        Self::authenticated_with_network(authorizer, move || network.clone())
    }

    /// Resolve current ICE settings for each newly authorized peer.
    pub fn authenticated_with_network(
        authorizer: NodeAuthorizer,
        network: impl Fn() -> MediaNetwork + Send + Sync + 'static,
    ) -> Arc<Self> {
        Self::with_authority(Authority::Accounts(authorizer), network)
    }

    fn with_authority(
        authorization: Authority,
        network: impl Fn() -> MediaNetwork + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            authorization,
            network: Box::new(network),
            permits: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            rooms: Mutex::new(HashMap::new()),
            stopping: watch::channel(false).0,
            next_id: AtomicU64::new(1),
            received: AtomicU64::new(0),
            forwarded: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
        })
    }

    pub fn router(self: &Arc<Self>) -> Router {
        Router::new()
            .route("/health/live", get(|| async { StatusCode::NO_CONTENT }))
            .route("/health/ready", get(ready))
            .with_state(self.clone())
            .merge(self.signaling_router())
    }

    /// Mount signaling on a shared HTTPS ingress while keeping authorization private.
    pub fn signaling_router(self: &Arc<Self>) -> Router {
        Router::new()
            .route("/voice/{room}", get(upgrade))
            .with_state(self.clone())
    }

    pub fn shutdown(&self) {
        self.stopping.send_replace(true);
    }

    pub async fn stopping(&self) {
        let mut signal = self.stopping.subscribe();
        let _ = signal.wait_for(|stopping| *stopping).await;
    }

    pub async fn drain(&self) {
        drop(self.permits.acquire_many(MAX_CONNECTIONS as u32).await);
    }

    pub fn stats(&self) -> SfuStats {
        let rooms = self.rooms();
        SfuStats {
            rooms: rooms.len(),
            participants: rooms.values().map(|room| room.members.len()).sum(),
            received_packets: self.received.load(Relaxed),
            forwarded_packets: self.forwarded.load(Relaxed),
            egress_drops: self.dropped.load(Relaxed),
            ingress_drops: self.rejected.load(Relaxed),
        }
    }

    fn rooms(&self) -> MutexGuard<'_, HashMap<String, Room>> {
        self.rooms
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn join(self: &Arc<Self>, room: String, user: Option<Uuid>) -> Result<Participant, StatusCode> {
        let mut rooms = self.rooms();
        if *self.stopping.borrow() {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        let state = rooms.entry(room.clone()).or_default();
        if state.members.len() >= MAX_PARTICIPANTS {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        if user.is_some_and(|user| {
            state
                .members
                .values()
                .any(|source| source.user == Some(user))
        }) {
            return Err(StatusCode::CONFLICT);
        }
        let id = self.next_id.fetch_add(1, Relaxed);
        let source = broadcast::channel(MEDIA_QUEUE).0;
        let resume = user.map(|_| {
            let (sender, receiver) = mpsc::channel(1);
            (Uuid::new_v4(), sender, receiver)
        });
        state.members.insert(
            id,
            Source {
                user,
                audio: VoiceAudioState::default(),
                packets: source.clone(),
                resume: resume
                    .as_ref()
                    .map(|(key, sender, _)| (*key, sender.clone())),
                video: video::MemberVideo::default(),
            },
        );
        state.changes.send_replace(());
        Ok(Participant {
            sfu: self.clone(),
            room,
            id,
            source,
            resume: resume.map(|(key, _, receiver)| (key, receiver)),
            changes: state.changes.subscribe(),
        })
    }
}

async fn ready(State(sfu): State<Arc<Sfu>>) -> StatusCode {
    if *sfu.stopping.borrow() {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::NO_CONTENT
    }
}

struct Participant {
    sfu: Arc<Sfu>,
    room: String,
    id: u64,
    source: broadcast::Sender<ForwardedPacket>,
    resume: Option<(Uuid, mpsc::Receiver<WebSocket>)>,
    changes: watch::Receiver<()>,
}

impl Participant {
    fn roster(&self) -> VoiceRoster {
        let mut roster = VoiceRoster::default();
        if let Some(room) = self.sfu.rooms().get(&self.room) {
            for source in room.members.values() {
                let Some(user) = source.user else { continue };
                let id = user.to_string();
                if source.audio.muted || source.audio.deafened {
                    roster.audio_states.insert(id.clone(), source.audio);
                }
                roster.user_ids.push(id);
            }
        }
        roster.user_ids.sort_unstable();
        roster.supports_audio_state = !roster.user_ids.is_empty();
        roster
    }

    fn update_audio(
        &self,
        state: VoiceAudioState,
        window: &mut Instant,
        count: &mut u8,
    ) -> Result<()> {
        if window.elapsed() >= Duration::from_secs(1) {
            *window = Instant::now();
            *count = 0;
        }
        ensure!(*count < 16, "voice status quota exceeded");
        *count += 1;
        let mut rooms = self.sfu.rooms();
        let room = rooms.get_mut(&self.room).context("voice room ended")?;
        let source = room
            .members
            .get_mut(&self.id)
            .context("voice member left")?;
        ensure!(source.user.is_some(), "voice status requires an account");
        if source.audio != state {
            source.audio = state;
            room.changes.send_replace(());
        }
        Ok(())
    }
}

impl Drop for Participant {
    fn drop(&mut self) {
        let mut rooms = self.sfu.rooms();
        if let Some(room) = rooms.get_mut(&self.room) {
            if let Some(source) = room.members.remove(&self.id) {
                source.video.stop();
            }
            room.changes.send_replace(());
            if room.members.is_empty() {
                rooms.remove(&self.room);
            }
        }
    }
}

async fn upgrade(
    State(sfu): State<Arc<Sfu>>,
    Path(room): Path<String>,
    headers: HeaderMap,
    socket: WebSocketUpgrade,
) -> Response {
    if *sfu.stopping.borrow() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if room.is_empty()
        || room.len() > 64
        || !room
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if let Some(key) = headers.get(RESUME_HEADER) {
        return resume_upgrade(&sfu, &room, key, socket);
    }
    let Ok(permit) = sfu.permits.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let mut credentials = headers.get_all(AUTHORIZATION).iter();
    let Some(credential) = credentials.next() else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if credentials.next().is_some() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let (room, lease) = match &sfu.authorization {
        Authority::Development(expected) => {
            if !bool::from(credential.as_bytes().ct_eq(expected.as_bytes())) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            (room, None)
        }
        Authority::Accounts(authorizer) => {
            let Ok(room) = room.parse::<Uuid>() else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            let Some((scheme, token)) = credential
                .to_str()
                .ok()
                .and_then(|header| header.split_once(' '))
            else {
                return StatusCode::UNAUTHORIZED.into_response();
            };
            if !scheme.eq_ignore_ascii_case("bearer") || token.len() != 43 {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let grant = relay_protocol::control::VoiceGrantCheck {
                room_id: room,
                token: token.to_owned(),
            };
            let identity = match authorizer.claim(&grant).await {
                Ok(identity) if identity.room_id == room => identity,
                Ok(_) | Err(AdmissionError::Denied) => {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Err(AdmissionError::Unavailable) => {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
            };
            (room.to_string(), Some(Lease { grant, identity }))
        }
    };
    let member = match sfu.join(room, lease.as_ref().map(|lease| lease.identity.user_id)) {
        Ok(member) => member,
        Err(status) => return status.into_response(),
    };
    let resume_key = member.resume.as_ref().map(|(key, _)| key.to_string());
    let roster = headers.get(ROSTER_HEADER).is_some_and(|value| value == "1");
    let video = headers.get(VIDEO_HEADER).is_some_and(|value| value == "1");
    let mut response = socket_limits(socket).on_upgrade(move |mut socket| async move {
        let _permit = permit;
        if serve_client(&mut socket, member, lease, roster, video)
            .await
            .is_err()
        {
            tracing::debug!("voice signaling session closed");
        }
    });
    if video {
        response
            .headers_mut()
            .insert(VIDEO_HEADER, HeaderValue::from_static("1"));
    }
    if let Some(mut value) = resume_key.and_then(|key| HeaderValue::from_str(&key).ok()) {
        value.set_sensitive(true);
        response.headers_mut().insert(RESUME_HEADER, value);
    }
    response
}

fn resume_upgrade(sfu: &Sfu, room: &str, key: &HeaderValue, socket: WebSocketUpgrade) -> Response {
    let Some((room, key)) = room
        .parse::<Uuid>()
        .ok()
        .zip(key.to_str().ok().and_then(|key| key.parse::<Uuid>().ok()))
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let sender = sfu.rooms().get(&room.to_string()).and_then(|room| {
        room.members
            .values()
            .filter_map(|source| source.resume.as_ref())
            .find(|(expected, _)| bool::from(expected.as_bytes().ct_eq(key.as_bytes())))
            .map(|(_, sender)| sender.clone())
    });
    let Some(sender) = sender else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Ok(permit) = sender.try_reserve_owned() else {
        return StatusCode::CONFLICT.into_response();
    };
    socket_limits(socket).on_upgrade(move |socket| async move {
        permit.send(socket);
    })
}

fn socket_limits(socket: WebSocketUpgrade) -> WebSocketUpgrade {
    socket
        .read_buffer_size(8192)
        .write_buffer_size(0)
        .max_message_size(MAX_SIGNAL_BYTES)
        .max_frame_size(MAX_SIGNAL_BYTES)
        .max_write_buffer_size(MAX_SIGNAL_BYTES * 3)
}

async fn serve_client(
    socket: &mut WebSocket,
    mut member: Participant,
    lease: Option<Lease>,
    roster: bool,
    video: bool,
) -> Result<()> {
    let hello = tokio::select! {
        () = member.sfu.stopping() => return Ok(()),
        hello = tokio::time::timeout(NEGOTIATION_TIMEOUT, read_signal(socket)) => hello??,
    };
    ensure!(
        matches!(hello.payload, Some(Payload::ClientHello(hello)) if hello.supported_protocol_majors.contains(&PROTOCOL_MAJOR)),
        "expected a voice protocol hello"
    );
    send_signal(
        socket,
        Message::Binary(encode(
            hello.message_id,
            Payload::ServerHello(ServerHello {
                selected_protocol_major: PROTOCOL_MAJOR,
            }),
        )),
    )
    .await?;
    let network = (member.sfu.network)();
    let (peer, mut events) = create_peer(&network, video, MAX_PARTICIPANTS - 1).await?;
    let resume = member.resume.take().map(|(_, receiver)| receiver);
    let result = tokio::select! {
        () = member.sfu.stopping() => Ok(()),
        result = run_session(socket, &member, peer.as_ref(), &mut events, resume, (roster, video)) => result,
        () = lease_expired(&member.sfu.authorization, lease) => {
            tracing::info!("voice authorization ended");
            Ok(())
        }
    };
    drop(member);
    let _ = tokio::time::timeout(Duration::from_secs(2), peer.close()).await;
    result
}

async fn lease_expired(authority: &Authority, lease: Option<Lease>) {
    let (Authority::Accounts(authorizer), Some(lease)) = (authority, lease) else {
        return std::future::pending().await;
    };
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        match authorizer.renew(&lease.grant).await {
            Ok(identity)
                if identity.user_id == lease.identity.user_id
                    && identity.session_id == lease.identity.session_id
                    && identity.room_id == lease.identity.room_id => {}
            _ => return,
        }
    }
}

async fn send_signal(socket: &mut WebSocket, message: Message) -> Result<()> {
    tokio::time::timeout(NEGOTIATION_TIMEOUT, socket.send(message)).await??;
    Ok(())
}

async fn read_signal(socket: &mut WebSocket) -> Result<relay_protocol::v1::Envelope> {
    loop {
        match socket.recv().await {
            Some(Ok(Message::Binary(bytes))) => return decode(bytes),
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            _ => {
                return Err(anyhow!(
                    "voice signaling socket closed or sent a nonbinary signal"
                ));
            }
        }
    }
}

struct Subscription {
    sender: Arc<dyn RtpSender>,
    forwarding: JoinHandle<()>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.forwarding.abort();
    }
}

async fn sync_subscriptions(
    member: &Participant,
    peer: &dyn PeerConnection,
    subscriptions: &mut HashMap<u64, Subscription>,
) -> Result<bool> {
    let sources = member
        .sfu
        .rooms()
        .get(&member.room)
        .map(|room| room.members.clone())
        .unwrap_or_default();
    let removed: Vec<_> = subscriptions
        .keys()
        .filter(|id| !sources.contains_key(id))
        .copied()
        .collect();
    let mut changed = !removed.is_empty();
    for id in removed {
        if let Some(subscription) = subscriptions.remove(&id) {
            peer.remove_track(&subscription.sender).await?;
        }
    }
    for (id, source) in sources {
        if id == member.id || subscriptions.contains_key(&id) {
            continue;
        }
        ensure!(
            peer.get_transceivers().await.len() < MAX_TRANSCEIVERS_PER_SESSION,
            "voice connection must rejoin after subscription churn"
        );
        let stream_id = source.user.map_or_else(
            || format!("participant-{id}"),
            |user| format!("{user}/{id}"),
        );
        let media = audio_track(stream_id);
        let ssrc = media
            .ssrcs()
            .next()
            .ok_or_else(|| anyhow!("missing voice downlink SSRC"))?;
        let track = Arc::new(TrackLocalStaticRTP::new(media));
        let downlink = peer
            .add_transceiver_from_track(
                track.clone(),
                Some(RTCRtpTransceiverInit {
                    direction: RTCRtpTransceiverDirection::Sendonly,
                    ..Default::default()
                }),
            )
            .await?;
        let sender = downlink
            .sender()
            .await?
            .ok_or_else(|| anyhow!("missing voice downlink sender"))?;
        let packets = source.packets.subscribe();
        let forwarding = tokio::spawn(forward(track, ssrc, packets, member.sfu.clone(), || true));
        subscriptions.insert(id, Subscription { sender, forwarding });
        changed = true;
    }
    Ok(changed)
}

async fn run_session(
    socket: &mut WebSocket,
    member: &Participant,
    peer: &dyn PeerConnection,
    events: &mut PeerEvents,
    mut resume: Option<mpsc::Receiver<WebSocket>>,
    (roster, video_enabled): (bool, bool),
) -> Result<()> {
    peer.add_transceiver_from_kind(
        RtpCodecKind::Audio,
        Some(RTCRtpTransceiverInit {
            direction: RTCRtpTransceiverDirection::Recvonly,
            ..Default::default()
        }),
    )
    .await?;
    if video_enabled {
        peer.add_transceiver_from_kind(
            RtpCodecKind::Audio,
            Some(RTCRtpTransceiverInit {
                direction: RTCRtpTransceiverDirection::Recvonly,
                ..Default::default()
            }),
        )
        .await?;
        for _ in SourceKind::ALL {
            peer.add_transceiver_from_kind(
                RtpCodecKind::Video,
                Some(RTCRtpTransceiverInit {
                    direction: RTCRtpTransceiverDirection::Recvonly,
                    ..Default::default()
                }),
            )
            .await?;
        }
    }
    let mut subscriptions = HashMap::new();
    let mut video_subscriptions = HashMap::new();
    let mut audio_subscriptions = HashMap::new();
    let (selected_video, _) = watch::channel(Vec::new());
    let mut membership = member.changes.clone();
    let mut incoming = JoinSet::new();
    let mut publishing = false;
    let mut sharing_audio = false;
    let mut video_publishers = [false; 2];
    let mut previous_catalog = None;
    let mut intent_window = Instant::now();
    let mut intents = 0;
    let mut offer_number = 0_u64;
    let mut keepalive = tokio::time::interval(Duration::from_secs(20));
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut ping_id = 0u64;
    let mut awaiting_pong = None;
    let mut restart = false;
    let mut last_restart: Option<Instant> = None;
    let mut disconnected = None;
    let mut previous_roster = None;
    let mut audio_window = Instant::now();
    let mut audio_count = 0;
    let mut connection_check = tokio::time::interval(Duration::from_secs(1));
    connection_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        membership.borrow_and_update();
        let mut changed = sync_subscriptions(member, peer, &mut subscriptions).await?;
        if video_enabled {
            changed |= video::sync(
                member,
                peer,
                &mut video_subscriptions,
                &mut audio_subscriptions,
                events.estimated_bitrate.clone(),
                &selected_video,
            )
            .await?;
        }
        if restart || changed || offer_number == 0 {
            let options = if restart {
                last_restart = Some(Instant::now());
                restart = false;
                Some(RTCOfferOptions { ice_restart: true })
            } else {
                None
            };
            offer_number += 1;
            let id = offer_number.to_string();
            let offer = peer.create_offer(options).await?;
            let sdp = local_sdp(peer, events, offer).await?;
            send_signal(
                socket,
                Message::Binary(encode(id.clone(), Payload::VoiceOffer(VoiceOffer { sdp }))),
            )
            .await?;
            let response = tokio::time::timeout(NEGOTIATION_TIMEOUT, async {
                loop {
                    let signal = read_signal(socket).await?;
                    match signal.payload {
                        Some(Payload::VoiceRestart(_)) => {}
                        Some(Payload::VoiceAudioState(state)) if roster => {
                            member.update_audio(state, &mut audio_window, &mut audio_count)?;
                        }
                        Some(Payload::VideoIntent(intent)) if video_enabled => {
                            video::limited_intent(
                                member,
                                intent,
                                &mut intent_window,
                                &mut intents,
                            )?;
                        }
                        _ => return Ok::<_, anyhow::Error>(signal),
                    }
                }
            })
            .await??;
            awaiting_pong = None;
            ensure!(
                response.message_id == id,
                "unexpected voice answer identifier"
            );
            let Some(Payload::VoiceAnswer(answer)) = response.payload else {
                return Err(anyhow!("expected a voice answer"));
            };
            peer.set_remote_description(RTCSessionDescription::answer(answer.sdp)?)
                .await?;
        }
        if video_enabled {
            let catalog = video::catalog(member);
            if previous_catalog.as_ref() != Some(&catalog) {
                send_signal(
                    socket,
                    Message::Binary(encode(
                        String::new(),
                        Payload::VideoCatalog(catalog.clone()),
                    )),
                )
                .await?;
                previous_catalog = Some(catalog);
            }
        }
        if roster {
            let current = member.roster();
            if previous_roster.as_ref() != Some(&current) {
                send_signal(
                    socket,
                    Message::Binary(encode(String::new(), Payload::VoiceRoster(current.clone()))),
                )
                .await?;
                previous_roster = Some(current);
            }
        }

        loop {
            tokio::select! {
                update = membership.changed() => { update?; break; }
                Some(track) = events.tracks.recv() => {
                    match track.kind().await {
                        RtpCodecKind::Audio if video_enabled && track.stream_id().await == SHARE_AUDIO_UPLINK => {
                            if !sharing_audio {
                                sharing_audio = true;
                                let (sfu, room, id) = (member.sfu.clone(), member.room.clone(), member.id);
                                incoming.spawn(async move {
                                    video::publish(track, sfu, room, id, video::Uplink::Audio).await;
                                    video::Uplink::Audio
                                });
                            }
                        }
                        RtpCodecKind::Audio if !publishing => {
                            publishing = true;
                            let source = member.source.clone();
                            let sfu = member.sfu.clone();
                            incoming.spawn(async move {
                                publish(track, source, sfu).await;
                                video::Uplink::Voice
                            });
                        }
                        RtpCodecKind::Video if video_enabled => {
                            if let Some(kind) = SourceKind::from_uplink(&track.track_id().await)
                                && !video_publishers[kind.index()]
                            {
                                video_publishers[kind.index()] = true;
                                let sfu = member.sfu.clone();
                                let room = member.room.clone();
                                let id = member.id;
                                incoming.spawn(async move {
                                    video::publish(track, sfu, room, id, video::Uplink::Video(kind)).await;
                                    video::Uplink::Video(kind)
                                });
                            }
                        }
                        _ => {}
                    }
                }
                Some(Ok(kind)) = incoming.join_next(), if !incoming.is_empty() => {
                    match kind {
                        video::Uplink::Voice => publishing = false,
                        video::Uplink::Video(kind) => video_publishers[kind.index()] = false,
                        video::Uplink::Audio => sharing_audio = false,
                    }
                }
                changed = events.state.changed() => {
                    changed?;
                    if matches!(*events.state.borrow(), RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed) {
                        return Ok(());
                    }
                }
                next = socket.recv() => match next {
                    Some(Ok(Message::Pong(bytes))) if bytes.as_ref() == ping_id.to_be_bytes() => awaiting_pong = None,
                    Some(Ok(Message::Pong(_) | Message::Ping(_))) => {}
                    Some(Ok(Message::Binary(bytes))) => {
                        match decode(bytes)?.payload {
                            Some(Payload::VoiceAudioState(state)) if roster => {
                                member.update_audio(state, &mut audio_window, &mut audio_count)?;
                            }
                            Some(Payload::VoiceRestart(_)) => {
                                if last_restart.is_none_or(|previous| previous.elapsed() >= Duration::from_secs(15)) {
                                    restart = true;
                                    break;
                                }
                            }
                            Some(Payload::VideoIntent(intent)) if video_enabled => {
                                video::limited_intent(member, intent, &mut intent_window, &mut intents)?;
                                break;
                            }
                            _ => return Ok(()),
                        }
                    }
                    Some(Ok(_)) => return Ok(()),
                    _ => {
                        if !resume_socket(socket, resume.as_mut()).await { return Ok(()); }
                        previous_roster = None;
                        awaiting_pong = None;
                        break;
                    }
                },
                _ = connection_check.tick() => {
                    if *events.state.borrow() == RTCPeerConnectionState::Disconnected {
                        let elapsed = disconnected.get_or_insert_with(Instant::now).elapsed();
                        if elapsed >= Duration::from_secs(15) {
                            return Ok(());
                        }
                        if elapsed >= Duration::from_secs(3)
                            && last_restart.is_none_or(|previous| previous.elapsed() >= Duration::from_secs(15))
                        {
                            restart = true;
                            break;
                        }
                    } else {
                        disconnected = None;
                    }
                }
                _ = keepalive.tick() => {
                    ping_id = ping_id.wrapping_add(1);
                    if send_signal(socket, Message::Ping(ping_id.to_be_bytes().to_vec().into())).await.is_err() {
                        if !resume_socket(socket, resume.as_mut()).await { return Ok(()); }
                        previous_roster = None;
                        awaiting_pong = None;
                        break;
                    }
                    awaiting_pong = Some(tokio::time::Instant::now() + Duration::from_secs(10));
                }
                _ = pong_expiry(awaiting_pong) => {
                    if !resume_socket(socket, resume.as_mut()).await { return Ok(()); }
                    previous_roster = None;
                    awaiting_pong = None;
                    break;
                }
            }
        }
    }
}

async fn pong_expiry(deadline: Option<tokio::time::Instant>) {
    if let Some(deadline) = deadline {
        tokio::time::sleep_until(deadline).await;
    } else {
        std::future::pending().await
    }
}

async fn resume_socket(
    socket: &mut WebSocket,
    resume: Option<&mut mpsc::Receiver<WebSocket>>,
) -> bool {
    if let Some(resume) = resume
        && let Ok(Some(replacement)) =
            tokio::time::timeout(Duration::from_secs(12), resume.recv()).await
    {
        *socket = replacement;
        tracing::debug!("voice signaling resumed");
        return true;
    }
    false
}

async fn publish(
    track: Arc<dyn TrackRemote>,
    source: broadcast::Sender<ForwardedPacket>,
    sfu: Arc<Sfu>,
) {
    if track.kind().await != RtpCodecKind::Audio {
        return;
    }
    let mut window = Instant::now();
    let mut packet_count = 0;
    while let Some(event) = track.poll().await {
        match event {
            TrackRemoteEvent::OnRtpPacket(packet) => {
                let arriving = Instant::now();
                if arriving.duration_since(window) >= Duration::from_secs(1) {
                    window = arriving;
                    packet_count = 0;
                }
                if packet_count >= MAX_UPLINK_PACKETS_PER_SECOND
                    || packet.payload.is_empty()
                    || packet.payload.len() > 1275
                {
                    sfu.rejected.fetch_add(1, Relaxed);
                    continue;
                }
                packet_count += 1;
                sfu.received.fetch_add(1, Relaxed);
                let packet = Packet {
                    header: Header {
                        version: 2,
                        marker: packet.header.marker,
                        sequence_number: packet.header.sequence_number,
                        timestamp: packet.header.timestamp,
                        ..Default::default()
                    },
                    payload: packet.payload,
                };
                let _ = source.send(ForwardedPacket { arriving, packet });
            }
            TrackRemoteEvent::OnEnded => return,
            _ => {}
        }
    }
}

async fn forward(
    track: Arc<TrackLocalStaticRTP>,
    ssrc: u32,
    mut packets: broadcast::Receiver<ForwardedPacket>,
    sfu: Arc<Sfu>,
    enabled: impl Fn() -> bool,
) {
    loop {
        match packets.recv().await {
            Ok(mut packet) => {
                if !enabled() {
                    continue;
                }
                let remaining = MAX_PACKET_AGE.saturating_sub(packet.arriving.elapsed());
                packet.packet.header.ssrc = ssrc;
                packet.packet.header.payload_type = OPUS_PAYLOAD;
                if !remaining.is_zero()
                    && matches!(
                        tokio::time::timeout(remaining, track.write_rtp(packet.packet)).await,
                        Ok(Ok(()))
                    )
                {
                    sfu.forwarded.fetch_add(1, Relaxed);
                } else {
                    sfu.dropped.fetch_add(1, Relaxed);
                }
            }
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                sfu.dropped.fetch_add(skipped, Relaxed);
            }
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}

#[cfg(test)]
mod room_tests {
    use super::*;

    #[test]
    fn room_changes_wake_only_members_of_that_room() {
        let sfu = Sfu::new("relay-test-only-room-access-key", MediaNetwork::default()).unwrap();
        let left = sfu.join("left".into(), None).unwrap();
        let right = sfu.join("right".into(), None).unwrap();
        let mut left_changes = left.changes.clone();
        let right_changes = right.changes.clone();

        let joined = sfu.join("left".into(), None).unwrap();
        assert!(left_changes.has_changed().unwrap());
        assert!(!right_changes.has_changed().unwrap());
        left_changes.borrow_and_update();

        drop(joined);
        assert!(left_changes.has_changed().unwrap());
        assert!(!right_changes.has_changed().unwrap());
    }
}
