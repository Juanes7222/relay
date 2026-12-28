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
use relay_protocol::v1::{ClientHello, PROTOCOL_MAJOR, VoiceAnswer, envelope::Payload};
use rtc::{media::Sample, rtp::packet::Packet};
use tokio::{
    net::TcpStream,
    sync::{mpsc, watch},
    task::{JoinHandle, JoinSet},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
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
    signaling::{MAX_SIGNAL_BYTES, decode, encode},
    transport::{
        MediaNetwork, NEGOTIATION_TIMEOUT, OPUS_PAYLOAD, PeerEvents, audio_track, create_peer,
        local_sdp,
    },
};

pub const FRAME_DURATION: Duration = Duration::from_millis(20);
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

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
}

pub struct VoiceSession {
    peer: Arc<dyn PeerConnection>,
    track: Arc<TrackLocalStaticSample>,
    ssrc: u32,
    supervisor: Option<JoinHandle<()>>,
    stop: watch::Sender<bool>,
    state: watch::Receiver<RTCPeerConnectionState>,
    estimated_bitrate: Arc<AtomicU64>,
}

impl VoiceSession {
    pub async fn connect(
        url: &str,
        token: &str,
        network: &MediaNetwork,
    ) -> Result<(Self, mpsc::Receiver<VoicePacket>)> {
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
        request.headers_mut().insert(
            "Authorization",
            format!("Bearer {token}")
                .parse()
                .context("invalid voice credential")?,
        );
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_SIGNAL_BYTES))
            .max_frame_size(Some(MAX_SIGNAL_BYTES))
            .max_write_buffer_size(MAX_SIGNAL_BYTES * 3)
            .write_buffer_size(0);
        let (mut socket, _) = tokio::time::timeout(
            NEGOTIATION_TIMEOUT,
            connect_async_with_config(request, Some(config), false),
        )
        .await
        .context("voice signaling connect timed out")??;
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
        let driver_peer = peer.clone();
        let supervisor = tokio::spawn(async move {
            let mut inbound = JoinSet::new();
            tokio::select! {
                _ = stopping.changed() => {}
                result = run(&mut socket, driver_peer.as_ref(), &mut events, &packets, &mut inbound) => {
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
            },
            received,
        ))
    }

    pub fn state(&self) -> RTCPeerConnectionState {
        *self.state.borrow()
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
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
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

async fn run(
    socket: &mut Socket,
    peer: &dyn PeerConnection,
    events: &mut PeerEvents,
    packets: &mpsc::Sender<VoicePacket>,
    inbound: &mut JoinSet<()>,
) -> Result<()> {
    // Keep socket deadlines across track and connection events.
    let activity_deadline = tokio::time::sleep(Duration::from_secs(32));
    tokio::pin!(activity_deadline);
    loop {
        tokio::select! {
            next = socket.next() => {
                activity_deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(32));
                match next {
                    Some(Ok(Message::Binary(bytes))) => answer(socket, peer, events, decode(bytes)?, None).await?,
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {},
                    _ => return Ok(()),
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
            _ = &mut activity_deadline => anyhow::bail!("voice signaling timed out"),
        }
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
