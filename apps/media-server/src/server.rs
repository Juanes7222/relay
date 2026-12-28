use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow, ensure};
use axum::{
    Router,
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
    response::{IntoResponse, Response},
    routing::get,
};
use relay_protocol::v1::{PROTOCOL_MAJOR, ServerHello, VoiceOffer, envelope::Payload};
use rtc::{
    rtp::{header::Header, packet::Packet},
    rtp_transceiver::{
        RTCRtpTransceiverDirection, RTCRtpTransceiverInit, rtp_sender::RtpCodecKind,
    },
};
use subtle::ConstantTimeEq;
use tokio::{
    sync::{Semaphore, broadcast, watch},
    task::{JoinHandle, JoinSet},
};
use webrtc::{
    media_stream::{
        track_local::{TrackLocal, static_rtp::TrackLocalStaticRTP},
        track_remote::{TrackRemote, TrackRemoteEvent},
    },
    peer_connection::{PeerConnection, RTCPeerConnectionState, RTCSessionDescription},
    rtp_transceiver::RtpSender,
};

use crate::{
    signaling::{MAX_SIGNAL_BYTES, decode, encode},
    transport::{
        MediaNetwork, NEGOTIATION_TIMEOUT, OPUS_PAYLOAD, PeerEvents, audio_track, create_peer,
        local_sdp,
    },
};

const MAX_PARTICIPANTS: usize = 12;
const MAX_CONNECTIONS: usize = 48;
const MAX_TRANSCEIVERS_PER_SESSION: usize = 48;
const MAX_UPLINK_PACKETS_PER_SECOND: u32 = 100;
const MEDIA_QUEUE: usize = 4;
const MAX_PACKET_AGE: Duration = Duration::from_millis(60);

type Room = HashMap<u64, broadcast::Sender<ForwardedPacket>>;

#[derive(Clone)]
struct ForwardedPacket {
    arriving: Instant,
    packet: Packet,
}

pub struct Sfu {
    authorization: String,
    network: MediaNetwork,
    permits: Arc<Semaphore>,
    rooms: Mutex<HashMap<String, Room>>,
    membership: watch::Sender<()>,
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
        Ok(Arc::new(Self {
            authorization: format!("Bearer {token}"),
            network,
            permits: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            rooms: Mutex::new(HashMap::new()),
            membership: watch::channel(()).0,
            next_id: AtomicU64::new(1),
            received: AtomicU64::new(0),
            forwarded: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
        }))
    }

    pub fn router(self: &Arc<Self>) -> Router {
        Router::new()
            .route("/voice/{room}", get(upgrade))
            .with_state(self.clone())
    }

    pub fn stats(&self) -> SfuStats {
        let rooms = self.rooms();
        SfuStats {
            rooms: rooms.len(),
            participants: rooms.values().map(HashMap::len).sum(),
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

    fn join(self: &Arc<Self>, room: String) -> Result<Participant> {
        let mut rooms = self.rooms();
        let members = rooms.entry(room.clone()).or_default();
        ensure!(members.len() < MAX_PARTICIPANTS, "voice room is full");
        let id = self.next_id.fetch_add(1, Relaxed);
        let source = broadcast::channel(MEDIA_QUEUE).0;
        members.insert(id, source.clone());
        self.membership.send_replace(());
        Ok(Participant {
            sfu: self.clone(),
            room,
            id,
            source,
        })
    }
}

struct Participant {
    sfu: Arc<Sfu>,
    room: String,
    id: u64,
    source: broadcast::Sender<ForwardedPacket>,
}

impl Drop for Participant {
    fn drop(&mut self) {
        let mut rooms = self.sfu.rooms();
        if let Some(members) = rooms.get_mut(&self.room) {
            members.remove(&self.id);
            if members.is_empty() {
                rooms.remove(&self.room);
            }
        }
        self.sfu.membership.send_replace(());
    }
}

async fn upgrade(
    State(sfu): State<Arc<Sfu>>,
    Path(room): Path<String>,
    headers: HeaderMap,
    socket: WebSocketUpgrade,
) -> Response {
    let authorized = headers
        .get(AUTHORIZATION)
        .is_some_and(|value| bool::from(value.as_bytes().ct_eq(sfu.authorization.as_bytes())));
    if !authorized {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if room.is_empty()
        || room.len() > 64
        || !room
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Ok(permit) = sfu.permits.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    socket
        .max_message_size(MAX_SIGNAL_BYTES)
        .max_frame_size(MAX_SIGNAL_BYTES)
        .max_write_buffer_size(MAX_SIGNAL_BYTES * 3)
        .on_upgrade(move |mut socket| async move {
            let _permit = permit;
            if serve_client(&mut socket, sfu, room).await.is_err() {
                tracing::debug!("voice signaling session closed");
            }
        })
}

async fn serve_client(socket: &mut WebSocket, sfu: Arc<Sfu>, room: String) -> Result<()> {
    let hello = tokio::time::timeout(NEGOTIATION_TIMEOUT, read_signal(socket)).await??;
    ensure!(
        matches!(hello.payload, Some(Payload::ClientHello(hello)) if hello.supported_protocol_majors.contains(&PROTOCOL_MAJOR)),
        "expected a voice protocol hello"
    );
    let member = sfu.join(room)?;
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
    let (peer, mut events) = create_peer(&sfu.network).await?;
    let result = run_session(socket, &member, peer.as_ref(), &mut events).await;
    drop(member);
    let _ = tokio::time::timeout(Duration::from_secs(2), peer.close()).await;
    result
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
        .cloned()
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
        let media = audio_track(format!("participant-{id}"));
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
        let packets = source.subscribe();
        let forwarding = tokio::spawn(forward(track, ssrc, packets, member.sfu.clone()));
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
) -> Result<()> {
    peer.add_transceiver_from_kind(
        RtpCodecKind::Audio,
        Some(RTCRtpTransceiverInit {
            direction: RTCRtpTransceiverDirection::Recvonly,
            ..Default::default()
        }),
    )
    .await?;
    let mut subscriptions = HashMap::new();
    let mut membership = member.sfu.membership.subscribe();
    let mut incoming = JoinSet::new();
    let mut publishing = false;
    let mut offer_number = 0_u64;
    let mut keepalive = tokio::time::interval(Duration::from_secs(10));
    let mut last_rx = Instant::now();

    loop {
        membership.borrow_and_update();
        if sync_subscriptions(member, peer, &mut subscriptions).await? || offer_number == 0 {
            offer_number += 1;
            let id = offer_number.to_string();
            let offer = peer.create_offer(None).await?;
            let sdp = local_sdp(peer, events, offer).await?;
            send_signal(
                socket,
                Message::Binary(encode(id.clone(), Payload::VoiceOffer(VoiceOffer { sdp }))),
            )
            .await?;
            let response = tokio::time::timeout(NEGOTIATION_TIMEOUT, read_signal(socket)).await??;
            last_rx = Instant::now();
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

        loop {
            tokio::select! {
                update = membership.changed() => { update?; break; }
                Some(track) = events.tracks.recv(), if !publishing => {
                    publishing = true;
                    incoming.spawn(publish(track, member.source.clone(), member.sfu.clone()));
                }
                changed = events.state.changed() => {
                    changed?;
                    if matches!(*events.state.borrow(), RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed) {
                        return Ok(());
                    }
                }
                next = socket.recv() => match next {
                    Some(Ok(Message::Pong(_) | Message::Ping(_))) => last_rx = Instant::now(),
                    _ => return Ok(()),
                },
                _ = keepalive.tick() => {
                    ensure!(last_rx.elapsed() < Duration::from_secs(30), "voice signaling timed out");
                    send_signal(socket, Message::Ping(Default::default())).await?;
                }
            }
        }
    }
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
) {
    loop {
        match packets.recv().await {
            Ok(mut packet) => {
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
