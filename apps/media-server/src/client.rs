use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use relay_protocol::v1::{
    ClientHello, DIRECT_RESUME_HEADER, PROTOCOL_MAJOR, VideoCatalog, VideoIntent, VoiceAnswer,
    VoiceAudioState, VoiceRestart, VoiceRoster, envelope::Payload,
};
use rtc::{media::Sample, rtp::packet::Packet, rtp_transceiver::rtp_sender::RtpCodecKind};
use tokio::{
    net::TcpStream,
    sync::{mpsc, watch},
    task::{JoinHandle, JoinSet},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{
        Message, client::IntoClientRequest, http::HeaderValue, protocol::WebSocketConfig,
    },
};
use webrtc::{
    media_stream::{
        track_local::static_sample::TrackLocalStaticSample,
        track_remote::{TrackRemote, TrackRemoteEvent},
    },
    peer_connection::{
        PeerConnection, RTCPeerConnectionState, RTCSessionDescription, RTCStatsReportEntry,
        StatsSelector,
    },
};

use crate::{
    admission::GrantProvider,
    signaling::{MAX_SIGNAL_BYTES, RESUME_HEADER, ROSTER_HEADER, VIDEO_HEADER, decode, encode},
    transport::{
        MediaNetwork, NEGOTIATION_TIMEOUT, OPUS_PAYLOAD, PeerEvents, audio_track, create_peer,
        initialize_tls, local_sdp,
    },
    video::{AvSync, IncomingVideo, SHARE_AUDIO_PREFIX, VideoPublisher, VideoSession},
};

pub const FRAME_DURATION: Duration = Duration::from_millis(20);
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

mod direct;
pub use direct::DirectCallError;

struct Resume {
    url: String,
    key: HeaderValue,
    authorization: Option<HeaderValue>,
}

enum SocketMode {
    Sfu { video: bool },
    Direct,
}

pub struct VoicePacket {
    pub participant: Arc<str>,
    pub received_at: Instant,
    pub rtp: Packet,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NetworkStats {
    pub packets_received: u64,
    pub packets_lost: i64,
    pub max_rtp_jitter_ms: f64,
    pub received_rtp_bytes: u64,
    pub ice_rtt_ms: Option<f64>,
    pub estimated_uplink_bps: Option<f64>,
    pub uplink_loss_fraction: Option<f64>,
    pub sent_rtp_bytes: u64,
    pub turn_relay: Option<bool>,
    pub signaling_resumes: u64,
    pub negotiations: u64,
}

#[derive(Default)]
struct SignalingStats {
    resumes: AtomicU64,
    negotiations: AtomicU64,
}

#[derive(Debug, thiserror::Error)]
#[error("voice WebSocket endpoint is missing")]
pub struct MissingVoiceEndpoint;

pub struct VoiceSession {
    peer: Arc<dyn PeerConnection>,
    track: Arc<TrackLocalStaticSample>,
    ssrc: u32,
    supervisor: Option<JoinHandle<()>>,
    stop: watch::Sender<bool>,
    state: watch::Receiver<RTCPeerConnectionState>,
    estimated_bitrate: Arc<AtomicU64>,
    restart: mpsc::Sender<()>,
    signaling: Arc<SignalingStats>,
    roster: watch::Receiver<Vec<String>>,
    voice_roster: watch::Receiver<VoiceRoster>,
    audio_state: watch::Sender<VoiceAudioState>,
    video: Option<VideoSession>,
}

impl VoiceSession {
    /// Obtain a fresh control grant and join the assigned voice channel.
    pub async fn connect_account(
        url: &str,
        account: &GrantProvider,
        network: &MediaNetwork,
    ) -> Result<(Self, mpsc::Receiver<VoicePacket>)> {
        Self::connect_account_inner(url, account, network, false).await
    }

    pub async fn connect_account_with_video(
        url: &str,
        account: &GrantProvider,
        network: &MediaNetwork,
    ) -> Result<(Self, mpsc::Receiver<VoicePacket>)> {
        Self::connect_account_inner(url, account, network, true).await
    }

    async fn connect_account_inner(
        url: &str,
        account: &GrantProvider,
        network: &MediaNetwork,
        video: bool,
    ) -> Result<(Self, mpsc::Receiver<VoicePacket>)> {
        let grant = account.issue().await?;
        let mut network = network.clone();
        if let Some(turn) = grant.turn {
            network.use_turn(turn);
        }
        Self::connect_inner(url, &grant.token, &network, video).await
    }

    pub async fn connect(
        url: &str,
        token: &str,
        network: &MediaNetwork,
    ) -> Result<(Self, mpsc::Receiver<VoicePacket>)> {
        Self::connect_inner(url, token, network, false).await
    }

    pub async fn connect_with_video(
        url: &str,
        token: &str,
        network: &MediaNetwork,
    ) -> Result<(Self, mpsc::Receiver<VoicePacket>)> {
        Self::connect_inner(url, token, network, true).await
    }

    async fn connect_inner(
        url: &str,
        token: &str,
        network: &MediaNetwork,
        want_video: bool,
    ) -> Result<(Self, mpsc::Receiver<VoicePacket>)> {
        let (mut socket, headers) =
            open_socket(url, token, SocketMode::Sfu { video: want_video }).await?;
        let publisher = if want_video && headers.get(VIDEO_HEADER).is_some_and(|v| v == "1") {
            Some(VideoPublisher::new()?)
        } else {
            None
        };
        let resume = headers.get(RESUME_HEADER).cloned().map(|mut key| {
            key.set_sensitive(true);
            Resume {
                url: url.to_owned(),
                key,
                authorization: None,
            }
        });
        let media = audio_track("microphone".into());
        let ssrc = media.ssrcs().next().context("voice track has no SSRC")?;
        let track = Arc::new(TrackLocalStaticSample::new(Instant::now(), media)?);
        let (peer, mut events) = create_peer(network, publisher.is_some(), 1).await?;
        let setup = async {
            let offer =
                tokio::time::timeout(NEGOTIATION_TIMEOUT, read_signal(&mut socket)).await??;
            answer(
                &mut socket,
                peer.as_ref(),
                &mut events,
                offer,
                Some((&track, publisher.as_ref())),
            )
            .await
        }
        .await;
        if let Err(error) = setup {
            let _ = peer.close().await;
            return Err(error);
        }
        Ok(Self::start_session(
            socket,
            peer,
            events,
            (track, ssrc),
            publisher,
            resume,
            None,
        ))
    }

    fn start_session(
        mut socket: Socket,
        peer: Arc<dyn PeerConnection>,
        mut events: PeerEvents,
        (track, ssrc): (Arc<TrackLocalStaticSample>, u32),
        publisher: Option<VideoPublisher>,
        resume: Option<Resume>,
        direct: Option<direct::Call>,
    ) -> (Self, mpsc::Receiver<VoicePacket>) {
        let state = events.state.clone();
        let estimated_bitrate = events.estimated_bitrate.clone();
        let (packets, received) = mpsc::channel(128);
        let (stop, mut stopping) = watch::channel(false);
        let (restart, mut restarts) = mpsc::channel(1);
        let (roster_updates, roster) = watch::channel(Vec::new());
        let (snapshots, voice_roster) = watch::channel(VoiceRoster::default());
        let (audio_state, audio) = watch::channel(VoiceAudioState::default());
        let feedback = publisher.clone();
        let (video, video_driver) = if let Some(mut publisher) = publisher {
            publisher.stopping = direct.as_ref().map(|_| stop.subscribe());
            let (intent, intents) = watch::channel(VideoIntent::default());
            let (updates, catalog) = watch::channel(VideoCatalog::default());
            let (tracks, incoming) = mpsc::channel(8);
            let sync = AvSync::default();
            (
                Some(VideoSession {
                    intent,
                    catalog,
                    incoming,
                    publisher,
                    sync: sync.clone(),
                }),
                Some(VideoDriver {
                    intents,
                    updates,
                    tracks,
                    sync,
                }),
            )
        } else {
            (None, None)
        };
        let driver_peer = peer.clone();
        let signaling = Arc::new(SignalingStats::default());
        signaling.negotiations.store(1, Relaxed);
        let stats = signaling.clone();
        let supervisor_stop = stop.clone();
        let supervisor = tokio::spawn(async move {
            let mut inbound = JoinSet::new();
            if let Some(feedback) = feedback {
                for track in feedback.uplinks.iter() {
                    inbound.spawn(track.feedback());
                }
            }
            tokio::select! {
                _ = stopping.changed() => {
                    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
                }
                result = run(
                    &mut socket, driver_peer.as_ref(), &mut events, &packets, &mut inbound,
                    DriverSignals { restarts: &mut restarts, resume: resume.as_ref(), stats: &stats, roster: &roster_updates, snapshots, audio, video: video_driver, direct },
                ) => {
                    if result.is_err() { tracing::debug!("voice connection ended"); }
                }
            }
            supervisor_stop.send_replace(true);
            inbound.shutdown().await;
            let _ = tokio::time::timeout(Duration::from_secs(2), driver_peer.close()).await;
        });
        (
            Self {
                peer,
                track,
                ssrc,
                supervisor: Some(supervisor),
                stop,
                state,
                estimated_bitrate,
                restart,
                signaling,
                roster,
                voice_roster,
                audio_state,
                video,
            },
            received,
        )
    }

    pub fn state(&self) -> RTCPeerConnectionState {
        if *self.stop.borrow() {
            RTCPeerConnectionState::Closed
        } else {
            *self.state.borrow()
        }
    }

    /// Whether this peer can currently publish audio.
    pub fn media_connected(&self) -> bool {
        self.state() == RTCPeerConnectionState::Connected
    }

    /// Authorized room occupants reported by the signaling service.
    pub fn roster(&self) -> watch::Receiver<Vec<String>> {
        self.roster.clone()
    }

    /// Occupants and their self-reported voice controls in one room snapshot.
    pub fn voice_roster(&self) -> watch::Receiver<VoiceRoster> {
        self.voice_roster.clone()
    }

    /// Advertise explicit controls only. This does not gate media or change playback.
    pub fn set_audio_state(&self, state: VoiceAudioState) {
        self.audio_state.send_if_modified(|previous| {
            if *previous == state {
                return false;
            }
            *previous = state;
            true
        });
    }

    pub fn take_video(&mut self) -> Option<VideoSession> {
        self.video.take()
    }

    /// Ask the SFU to restart ICE after a local network change.
    pub fn request_ice_restart(&self) {
        let _ = self.restart.try_send(());
    }

    pub async fn wait_connected(&mut self) -> Result<()> {
        let mut stopping = self.stop.subscribe();
        tokio::time::timeout(NEGOTIATION_TIMEOUT, async {
            tokio::select! {
                _ = stopping.wait_for(|closed| *closed) => {},
                _ = self.state.wait_for(|state| {
                    matches!(state, RTCPeerConnectionState::Connected | RTCPeerConnectionState::Closed | RTCPeerConnectionState::Failed)
                }) => {},
            }
        }).await.context("WebRTC connection timed out")?;
        ensure!(self.media_connected(), "WebRTC connection failed");
        Ok(())
    }

    pub async fn publish(&self, opus: Bytes) -> Result<()> {
        self.publish_after_gap(opus, 0).await
    }

    pub async fn publish_after_gap(&self, opus: Bytes, skipped_frames: u16) -> Result<()> {
        ensure!(
            self.state() == RTCPeerConnectionState::Connected,
            "voice transport is unavailable"
        );
        self.track
            .write_sample(
                self.ssrc,
                OPUS_PAYLOAD,
                &Sample {
                    data: opus,
                    duration: FRAME_DURATION,
                    prev_dropped_packets: skipped_frames,
                    ..Sample::new(Instant::now())
                },
                &[],
            )
            .await?;
        Ok(())
    }

    /// Read TWCC feedback without collecting the full peer connection report.
    pub fn estimated_uplink_bps(&self) -> Option<f64> {
        let estimate = self.estimated_bitrate.load(Relaxed);
        (estimate != 0).then_some(estimate as f64)
    }

    pub async fn stats(&self) -> NetworkStats {
        let report = self
            .peer
            .get_stats(Instant::now(), StatsSelector::None)
            .await;
        let mut stats = NetworkStats {
            estimated_uplink_bps: self.estimated_uplink_bps(),
            signaling_resumes: self.signaling.resumes.load(Relaxed),
            negotiations: self.signaling.negotiations.load(Relaxed),
            ..Default::default()
        };
        let selected_pair = report.iter().find_map(|entry| match entry {
            RTCStatsReportEntry::Transport(transport) => {
                report.get(&transport.selected_candidate_pair_id)
            }
            _ => None,
        });
        if let Some(RTCStatsReportEntry::IceCandidatePair(pair)) = selected_pair {
            stats.ice_rtt_ms =
                (pair.responses_received > 0).then_some(pair.current_round_trip_time * 1000.0);
            if let (
                Some(RTCStatsReportEntry::LocalCandidate(local)),
                Some(RTCStatsReportEntry::RemoteCandidate(remote)),
            ) = (
                report.get(&pair.local_candidate_id),
                report.get(&pair.remote_candidate_id),
            ) {
                use rtc::peer_connection::transport::RTCIceCandidateType::Relay;
                stats.turn_relay =
                    Some(local.candidate_type == Relay || remote.candidate_type == Relay);
            }
        }
        for entry in report.iter() {
            match entry {
                RTCStatsReportEntry::InboundRtp(inbound) => {
                    let stream = &inbound.received_rtp_stream_stats;
                    stats.packets_received += stream.packets_received;
                    stats.packets_lost += stream.packets_lost;
                    // WebRTC.rs 0.21 copies the RR jitter field in Opus RTP clock ticks.
                    if stream.rtp_stream_stats.kind == RtpCodecKind::Audio {
                        stats.max_rtp_jitter_ms = stats.max_rtp_jitter_ms.max(stream.jitter / 48.0);
                    }
                    stats.received_rtp_bytes += inbound.bytes_received;
                }
                RTCStatsReportEntry::RemoteInboundRtp(remote)
                    if remote.round_trip_time_measurements > 0
                        && remote.received_rtp_stream_stats.rtp_stream_stats.ssrc == self.ssrc =>
                {
                    stats.uplink_loss_fraction = Some(remote.fraction_lost);
                }
                RTCStatsReportEntry::OutboundRtp(outbound) => {
                    stats.sent_rtp_bytes += outbound.sent_rtp_stream_stats.bytes_sent;
                }
                _ => {}
            }
        }
        stats
    }

    pub async fn close(mut self) {
        self.stop.send_replace(true);
        if let Some(task) = self.supervisor.take() {
            let _ = task.await;
        }
    }
}

impl Drop for VoiceSession {
    fn drop(&mut self) {
        self.stop.send_replace(true);
    }
}

async fn open_socket(
    url: &str,
    token: &str,
    mode: SocketMode,
) -> Result<(Socket, tokio_tungstenite::tungstenite::http::HeaderMap)> {
    initialize_tls();
    let mut request = url
        .into_client_request()
        .context("invalid voice WebSocket URL")?;
    let uri = request.uri();
    ensure!(
        uri.scheme_str() == Some("wss")
            || (uri.scheme_str() == Some("ws")
                && matches!(uri.host(), Some("localhost" | "127.0.0.1" | "[::1]"))),
        "remote voice signaling requires wss"
    );
    let headers = request.headers_mut();
    headers.insert("Authorization", bearer_header(token)?);
    match mode {
        SocketMode::Sfu { video } => {
            headers.insert(ROSTER_HEADER, HeaderValue::from_static("1"));
            if video {
                headers.insert(VIDEO_HEADER, HeaderValue::from_static("1"));
            }
        }
        SocketMode::Direct => {
            headers.insert(DIRECT_RESUME_HEADER, HeaderValue::from_static("1"));
        }
    }
    let connection = tokio::time::timeout(
        NEGOTIATION_TIMEOUT,
        connect_async_with_config(request, Some(socket_config()), true),
    )
    .await
    .context("voice signaling connect timed out")?;
    let (mut socket, response) = match connection {
        Err(tokio_tungstenite::tungstenite::Error::Http(ref response))
            if response.status().as_u16() == 404 =>
        {
            return Err(MissingVoiceEndpoint.into());
        }
        result => result?,
    };
    socket
        .send(Message::Binary(encode(
            "hello".into(),
            Payload::ClientHello(ClientHello {
                supported_protocol_majors: vec![PROTOCOL_MAJOR],
            }),
        )))
        .await?;
    let hello = tokio::time::timeout(NEGOTIATION_TIMEOUT, read_signal(&mut socket)).await??;
    ensure!(
        hello.message_id == "hello"
            && matches!(hello.payload, Some(Payload::ServerHello(hello)) if hello.selected_protocol_major == PROTOCOL_MAJOR),
        "voice protocol negotiation failed"
    );
    Ok((socket, response.into_parts().0.headers))
}

fn bearer_header(token: &str) -> Result<HeaderValue> {
    let mut credential: HeaderValue = format!("Bearer {token}")
        .parse()
        .context("invalid voice credential")?;
    credential.set_sensitive(true);
    Ok(credential)
}

async fn read_signal(socket: &mut Socket) -> Result<relay_protocol::v1::Envelope> {
    loop {
        match tokio::time::timeout(Duration::from_secs(30), socket.next()).await? {
            Some(Ok(Message::Binary(bytes))) => return decode(bytes),
            Some(Ok(Message::Ping(_))) => {
                tokio::time::timeout(Duration::from_secs(2), socket.flush()).await??;
            }
            Some(Ok(Message::Pong(_))) => {}
            _ => anyhow::bail!("voice signaling disconnected"),
        }
    }
}

async fn answer(
    socket: &mut Socket,
    peer: &dyn PeerConnection,
    events: &mut PeerEvents,
    envelope: relay_protocol::v1::Envelope,
    uplinks: Option<(&Arc<TrackLocalStaticSample>, Option<&VideoPublisher>)>,
) -> Result<()> {
    let Some(Payload::VoiceOffer(offer)) = envelope.payload else {
        anyhow::bail!("expected WebRTC offer");
    };
    peer.set_remote_description(RTCSessionDescription::offer(offer.sdp)?)
        .await?;
    if let Some((microphone, video)) = uplinks {
        add_uplinks(peer, microphone, video).await?;
    }
    let answer = peer.create_answer(None).await?;
    let sdp = local_sdp(peer, events, answer).await?;
    tokio::time::timeout(
        Duration::from_secs(2),
        socket.send(Message::Binary(encode(
            envelope.message_id,
            Payload::VoiceAnswer(VoiceAnswer { sdp }),
        ))),
    )
    .await??;
    Ok(())
}

async fn add_uplinks(
    peer: &dyn PeerConnection,
    microphone: &Arc<TrackLocalStaticSample>,
    video: Option<&VideoPublisher>,
) -> Result<()> {
    peer.add_track(microphone.clone()).await?;
    if let Some(video) = video {
        for uplink in video.uplinks.iter() {
            peer.add_track(uplink.track.clone()).await?;
        }
    }
    Ok(())
}

struct DriverSignals<'a> {
    restarts: &'a mut mpsc::Receiver<()>,
    resume: Option<&'a Resume>,
    stats: &'a SignalingStats,
    roster: &'a watch::Sender<Vec<String>>,
    snapshots: watch::Sender<VoiceRoster>,
    audio: watch::Receiver<VoiceAudioState>,
    video: Option<VideoDriver>,
    direct: Option<direct::Call>,
}

struct VideoDriver {
    intents: watch::Receiver<VideoIntent>,
    updates: watch::Sender<VideoCatalog>,
    tracks: mpsc::Sender<IncomingVideo>,
    sync: AvSync,
}

async fn wait_intent(driver: Option<&mut VideoDriver>) -> VideoIntent {
    if let Some(driver) = driver
        && driver.intents.changed().await.is_ok()
    {
        return driver.intents.borrow_and_update().clone();
    }
    std::future::pending().await
}

async fn run(
    socket: &mut Socket,
    peer: &dyn PeerConnection,
    events: &mut PeerEvents,
    packets: &mpsc::Sender<VoicePacket>,
    inbound: &mut JoinSet<()>,
    mut signals: DriverSignals<'_>,
) -> Result<()> {
    // Keep socket deadlines across track and connection events.
    let inactivity = Duration::from_secs(if signals.direct.is_some() { 17 } else { 32 });
    let activity_deadline = tokio::time::sleep(inactivity);
    tokio::pin!(activity_deadline);
    let mut supports_audio_state = signals.direct.is_some();
    if let Some(direct) = &signals.direct {
        let roster = direct.roster();
        signals.roster.send_replace(roster.user_ids.clone());
        signals.snapshots.send_replace(roster);
    }
    loop {
        tokio::select! {
            changed = signals.audio.changed(), if supports_audio_state => {
                changed?;
                let state = *signals.audio.borrow_and_update();
                let frame = Message::Binary(encode(String::new(), Payload::VoiceAudioState(state)));
                if !matches!(tokio::time::timeout(Duration::from_secs(2), socket.send(frame)).await, Ok(Ok(()))) {
                    if !restore(socket, &mut signals).await { return Ok(()); }
                    activity_deadline.as_mut().reset(tokio::time::Instant::now() + inactivity);
                }
            }
            intent = wait_intent(signals.video.as_mut()) => {
                if let Some(direct) = &mut signals.direct {
                    direct.local_intent = intent.clone();
                    if let Some(video) = &signals.video {
                        video.updates.send_replace(direct.catalog());
                    }
                }
                let frame = Message::Binary(encode(String::new(), Payload::VideoIntent(intent)));
                if !matches!(tokio::time::timeout(Duration::from_secs(2), socket.send(frame.clone())).await, Ok(Ok(()))) {
                    if !restore(socket, &mut signals).await { return Ok(()); }
                    activity_deadline.as_mut().reset(tokio::time::Instant::now() + inactivity);
                    tokio::time::timeout(Duration::from_secs(2), socket.send(frame)).await??;
                }
            }
            Some(()) = signals.restarts.recv() => {
                if signals.direct.is_some() { return Ok(()); }
                let frame = Message::Binary(encode("restart".into(), Payload::VoiceRestart(VoiceRestart {})));
                tokio::time::timeout(Duration::from_secs(2), socket.send(frame)).await??;
            }
            next = socket.next() => {
                activity_deadline.as_mut().reset(tokio::time::Instant::now() + inactivity);
                match next {
                    Some(Ok(Message::Binary(bytes))) => {
                        let signal = decode(bytes)?;
                        match signal.payload {
                            Some(Payload::VoiceRoster(mut roster)) if signals.direct.is_none() => {
                                supports_audio_state = roster.supports_audio_state;
                                roster.user_ids.truncate(12);
                                roster.user_ids.retain(|user| user.parse::<uuid::Uuid>().is_ok());
                                roster.audio_states.retain(|id, _| roster.user_ids.contains(id));
                                if *signals.roster.borrow() != roster.user_ids {
                                    signals.roster.send_replace(roster.user_ids.clone());
                                }
                                signals.snapshots.send_replace(roster);
                            }
                            Some(Payload::VoiceOffer(_)) if signals.direct.is_none() => {
                                answer(socket, peer, events, signal, None).await?;
                                signals.stats.negotiations.fetch_add(1, Relaxed);
                            }
                            Some(Payload::VideoCatalog(catalog)) if signals.direct.is_none() => {
                                if let Some(video) = &signals.video {
                                    video.updates.send_replace(catalog);
                                }
                            }
                            Some(Payload::VideoIntent(intent)) => {
                                if let (Some(direct), Some(video)) = (&mut signals.direct, &signals.video) {
                                    direct.remote_intent = intent;
                                    video.updates.send_replace(direct.catalog());
                                }
                            }
                            Some(Payload::VoiceAudioState(state)) => {
                                if let Some(direct) = &signals.direct {
                                    signals.snapshots.send_modify(|snapshot| {
                                        snapshot.audio_states.insert(direct.remote.clone(), state);
                                    });
                                }
                            }
                            Some(Payload::RealtimeError(error)) if signals.direct.is_some() && error.fatal => return Ok(()),
                            _ => {}
                        }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {},
                    Some(Ok(Message::Close(_))) => return Ok(()),
                    Some(Ok(_)) => return Ok(()),
                    _ => {
                        if !restore(socket, &mut signals).await { return Ok(()); }
                        activity_deadline.as_mut().reset(tokio::time::Instant::now() + inactivity);
                    }
                }
            }
            Some(track) = events.tracks.recv() => {
                match track.kind().await {
                    RtpCodecKind::Audio if inbound.len() < 24 => {
                        let stream = track.stream_id().await;
                        let participant = match &signals.direct {
                            Some(direct) => direct.audio_participant(&stream),
                            None => Some(stream.into()),
                        };
                        let sync = signals.video.as_ref().map(|video| video.sync.clone());
                        if let Some(participant) = participant {
                            inbound.spawn(receive_track(track, participant, packets.clone(), sync));
                        }
                    }
                    RtpCodecKind::Video => {
                        if let Some(video) = &signals.video
                            && let Some(track) = IncomingVideo::new(track).await
                            && signals.direct.as_ref().is_none_or(|direct| direct.is_remote_video(track.id))
                        {
                            let _ = video.tracks.try_send(track);
                        }
                    }
                    _ => {}
                }
            }
            _ = inbound.join_next(), if !inbound.is_empty() => {},
            changed = events.state.changed() => {
                changed?;
                if matches!(*events.state.borrow(), RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed) {
                    return Ok(());
                }
            },
            _ = &mut activity_deadline => {
                if !restore(socket, &mut signals).await { anyhow::bail!("voice signaling timed out"); }
                activity_deadline.as_mut().reset(tokio::time::Instant::now() + inactivity);
            }
        }
    }
}

fn socket_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(8192)
        .max_message_size(Some(MAX_SIGNAL_BYTES))
        .max_frame_size(Some(MAX_SIGNAL_BYTES))
        .max_write_buffer_size(MAX_SIGNAL_BYTES * 3)
        .write_buffer_size(0)
}

async fn restore(socket: &mut Socket, signals: &mut DriverSignals<'_>) -> bool {
    let Some(resume) = signals.resume else {
        return false;
    };
    let restored = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let mut request = resume.url.as_str().into_client_request().ok()?;
            let headers = request.headers_mut();
            let direct = if let Some(authorization) = &resume.authorization {
                headers.insert("Authorization", authorization.clone());
                headers.insert(DIRECT_RESUME_HEADER, resume.key.clone());
                true
            } else {
                headers.insert(RESUME_HEADER, resume.key.clone());
                false
            };
            match tokio::time::timeout(
                Duration::from_secs(2),
                connect_async_with_config(request, Some(socket_config()), true),
            )
            .await
            {
                Ok(Ok((new, _))) if !direct => return Some(new),
                Ok(Ok((mut new, _))) => {
                    if let Ok(Ok(hello)) = tokio::time::timeout(Duration::from_secs(3), read_signal(&mut new)).await
                        && hello.message_id == "resume"
                        && matches!(hello.payload, Some(Payload::ServerHello(hello)) if hello.selected_protocol_major == PROTOCOL_MAJOR)
                    {
                        return Some(new);
                    }
                }
                Ok(Err(tokio_tungstenite::tungstenite::Error::Http(response)))
                    if response.status().as_u16() == 401 || direct && response.status().as_u16() == 404 =>
                {
                    return None;
                }
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await;
    if let Ok(Some(replacement)) = restored {
        *socket = replacement;
        signals.stats.resumes.fetch_add(1, Relaxed);
        // The last write may have been lost with the old socket.
        signals.audio.mark_changed();
        if signals.direct.is_some()
            && let Some(video) = &mut signals.video
        {
            video.intents.mark_changed();
        }
        tracing::debug!("voice signaling resumed");
        true
    } else {
        false
    }
}

async fn receive_track(
    track: Arc<dyn TrackRemote>,
    participant: Arc<str>,
    packets: mpsc::Sender<VoicePacket>,
    sync: Option<AvSync>,
) {
    let audio_clock = sync.and_then(|sync| {
        let id = participant.strip_prefix(SHARE_AUDIO_PREFIX)?.parse().ok()?;
        Some(sync.track(id))
    });
    while let Some(event) = track.poll().await {
        match event {
            TrackRemoteEvent::OnRtpPacket(rtp) => {
                let received_at = Instant::now();
                if let Some(clock) = &audio_clock {
                    clock.packet(rtp.header.timestamp, received_at);
                }
                let result = packets.try_send(VoicePacket {
                    participant: participant.clone(),
                    received_at,
                    rtp,
                });
                if matches!(result, Err(mpsc::error::TrySendError::Closed(_))) {
                    return;
                }
            }
            TrackRemoteEvent::OnRtcpPacket(reports) => {
                if let Some(clock) = &audio_clock {
                    clock.report(&reports);
                }
            }
            TrackRemoteEvent::OnEnded => return,
            _ => {}
        }
    }
}
