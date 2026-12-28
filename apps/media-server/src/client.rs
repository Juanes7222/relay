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
    ClientHello, PROTOCOL_MAJOR, VoiceAnswer, VoiceRestart, envelope::Payload,
};
use rtc::{media::Sample, rtp::packet::Packet};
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
    signaling::{MAX_SIGNAL_BYTES, RESUME_HEADER, decode, encode},
    transport::{
        MediaNetwork, NEGOTIATION_TIMEOUT, OPUS_PAYLOAD, PeerEvents, audio_track, create_peer,
        initialize_tls, local_sdp,
    },
};

pub const FRAME_DURATION: Duration = Duration::from_millis(20);
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Resume {
    url: String,
    key: HeaderValue,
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
}

impl VoiceSession {
    /// Obtain a fresh control grant and join the assigned voice channel.
    pub async fn connect_account(
        url: &str,
        account: &GrantProvider,
        network: &MediaNetwork,
    ) -> Result<(Self, mpsc::Receiver<VoicePacket>)> {
        let grant = account.issue().await?;
        let mut network = network.clone();
        if let Some(turn) = grant.turn {
            network.use_turn(turn);
        }
        Self::connect(url, &grant.token, &network).await
    }

    pub async fn connect(
        url: &str,
        token: &str,
        network: &MediaNetwork,
    ) -> Result<(Self, mpsc::Receiver<VoicePacket>)> {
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
        let mut credential: tokio_tungstenite::tungstenite::http::HeaderValue =
            format!("Bearer {token}")
                .parse()
                .context("invalid voice credential")?;
        credential.set_sensitive(true);
        request.headers_mut().insert("Authorization", credential);
        let (mut socket, response) = tokio::time::timeout(
            NEGOTIATION_TIMEOUT,
            connect_async_with_config(request, Some(socket_config()), true),
        )
        .await
        .context("voice signaling connect timed out")??;
        let resume = response
            .headers()
            .get(RESUME_HEADER)
            .cloned()
            .map(|mut key| {
                key.set_sensitive(true);
                Resume {
                    url: url.to_owned(),
                    key,
                }
            });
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
        let media = audio_track("microphone".into());
        let ssrc = media.ssrcs().next().context("voice track has no SSRC")?;
        let track = Arc::new(TrackLocalStaticSample::new(Instant::now(), media)?);
        let (peer, mut events) = create_peer(network).await?;
        let setup = async {
            let offer =
                tokio::time::timeout(NEGOTIATION_TIMEOUT, read_signal(&mut socket)).await??;
            answer(
                &mut socket,
                peer.as_ref(),
                &mut events,
                offer,
                Some(track.clone()),
            )
            .await
        }
        .await;
        if let Err(error) = setup {
            let _ = peer.close().await;
            return Err(error);
        }

        let state = events.state.clone();
        let estimated_bitrate = events.estimated_bitrate.clone();
        let (packets, received) = mpsc::channel(128);
        let (stop, mut stopping) = watch::channel(false);
        let (restart, mut restarts) = mpsc::channel(1);
        let driver_peer = peer.clone();
        let signaling = Arc::new(SignalingStats::default());
        signaling.negotiations.store(1, Relaxed);
        let stats = signaling.clone();
        let supervisor = tokio::spawn(async move {
            let mut inbound = JoinSet::new();
            tokio::select! {
                _ = stopping.changed() => {
                    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
                }
                result = run(
                    &mut socket, driver_peer.as_ref(), &mut events, &packets, &mut inbound,
                    DriverSignals { restarts: &mut restarts, resume: resume.as_ref(), stats: &stats },
                ) => {
                    if result.is_err() { tracing::debug!("voice connection ended"); }
                }
            }
            inbound.shutdown().await;
            let _ = tokio::time::timeout(Duration::from_secs(2), driver_peer.close()).await;
        });
        Ok((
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
            },
            received,
        ))
    }

    pub fn state(&self) -> RTCPeerConnectionState {
        *self.state.borrow()
    }

    /// Ask the SFU to restart ICE after a local network change.
    pub fn request_ice_restart(&self) {
        let _ = self.restart.try_send(());
    }

    pub async fn wait_connected(&mut self) -> Result<()> {
        let state = tokio::time::timeout(
            NEGOTIATION_TIMEOUT,
            self.state.wait_for(|state| {
                matches!(
                    state,
                    RTCPeerConnectionState::Connected
                        | RTCPeerConnectionState::Closed
                        | RTCPeerConnectionState::Failed
                )
            }),
        )
        .await
        .context("WebRTC connection timed out")??;
        ensure!(
            *state == RTCPeerConnectionState::Connected,
            "WebRTC connection failed"
        );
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

    pub async fn stats(&self) -> NetworkStats {
        let report = self
            .peer
            .get_stats(Instant::now(), StatsSelector::None)
            .await;
        let estimate = self.estimated_bitrate.load(Relaxed);
        let mut stats = NetworkStats {
            estimated_uplink_bps: (estimate != 0).then_some(estimate as f64),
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
                    stats.max_rtp_jitter_ms = stats.max_rtp_jitter_ms.max(stream.jitter / 48.0);
                    stats.received_rtp_bytes += inbound.bytes_received;
                }
                RTCStatsReportEntry::RemoteInboundRtp(remote)
                    if remote.round_trip_time_measurements > 0 =>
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
    microphone: Option<Arc<TrackLocalStaticSample>>,
) -> Result<()> {
    let Some(Payload::VoiceOffer(offer)) = envelope.payload else {
        anyhow::bail!("expected WebRTC offer");
    };
    peer.set_remote_description(RTCSessionDescription::offer(offer.sdp)?)
        .await?;
    if let Some(track) = microphone {
        peer.add_track(track).await?;
    }
    let answer = peer.create_answer(None).await?;
    let sdp = local_sdp(peer, events, answer).await?;
    socket
        .send(Message::Binary(encode(
            envelope.message_id,
            Payload::VoiceAnswer(VoiceAnswer { sdp }),
        )))
        .await?;
    Ok(())
}

struct DriverSignals<'a> {
    restarts: &'a mut mpsc::Receiver<()>,
    resume: Option<&'a Resume>,
    stats: &'a SignalingStats,
}

async fn run(
    socket: &mut Socket,
    peer: &dyn PeerConnection,
    events: &mut PeerEvents,
    packets: &mpsc::Sender<VoicePacket>,
    inbound: &mut JoinSet<()>,
    signals: DriverSignals<'_>,
) -> Result<()> {
    // Keep socket deadlines across track and connection events.
    let activity_deadline = tokio::time::sleep(Duration::from_secs(32));
    tokio::pin!(activity_deadline);
    loop {
        tokio::select! {
            Some(()) = signals.restarts.recv() => {
                let frame = Message::Binary(encode("restart".into(), Payload::VoiceRestart(VoiceRestart {})));
                tokio::time::timeout(Duration::from_secs(2), socket.send(frame)).await??;
            }
            next = socket.next() => {
                activity_deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(32));
                match next {
                    Some(Ok(Message::Binary(bytes))) => {
                        answer(socket, peer, events, decode(bytes)?, None).await?;
                        signals.stats.negotiations.fetch_add(1, Relaxed);
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {},
                    Some(Ok(Message::Close(_))) => return Ok(()),
                    Some(Ok(_)) => return Ok(()),
                    _ => {
                        if !restore(socket, signals.resume).await { return Ok(()); }
                        signals.stats.resumes.fetch_add(1, Relaxed);
                        activity_deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(32));
                    }
                }
            }
            Some(track) = events.tracks.recv() => {
                if inbound.len() < 24 {
                    inbound.spawn(receive_track(track, packets.clone()));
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
                if !restore(socket, signals.resume).await { anyhow::bail!("voice signaling timed out"); }
                signals.stats.resumes.fetch_add(1, Relaxed);
                activity_deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(32));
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

async fn restore(socket: &mut Socket, resume: Option<&Resume>) -> bool {
    let Some(resume) = resume else { return false };
    let restored = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let mut request = resume.url.as_str().into_client_request().ok()?;
            request
                .headers_mut()
                .insert(RESUME_HEADER, resume.key.clone());
            match tokio::time::timeout(
                Duration::from_secs(2),
                connect_async_with_config(request, Some(socket_config()), true),
            )
            .await
            {
                Ok(Ok((new, _))) => return Some(new),
                Ok(Err(tokio_tungstenite::tungstenite::Error::Http(response)))
                    if response.status().as_u16() == 401 =>
                {
                    return None;
                }
                _ => tokio::time::sleep(Duration::from_millis(250)).await,
            }
        }
    })
    .await;
    if let Ok(Some(replacement)) = restored {
        *socket = replacement;
        tracing::debug!("voice signaling resumed");
        true
    } else {
        false
    }
}

async fn receive_track(track: Arc<dyn TrackRemote>, packets: mpsc::Sender<VoicePacket>) {
    let participant: Arc<str> = track.stream_id().await.into();
    while let Some(event) = track.poll().await {
        match event {
            TrackRemoteEvent::OnRtpPacket(rtp) => {
                let result = packets.try_send(VoicePacket {
                    participant: participant.clone(),
                    received_at: Instant::now(),
                    rtp,
                });
                if matches!(result, Err(mpsc::error::TrySendError::Closed(_))) {
                    return;
                }
            }
            TrackRemoteEvent::OnEnded => return,
            _ => {}
        }
    }
}
