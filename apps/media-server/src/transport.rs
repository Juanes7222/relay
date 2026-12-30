use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use crate::video::feedback::KeyframeFeedback;
use anyhow::{Context, Result};
use rtc::{
    interceptor::{
        BandwidthEstimator, GCC_INITIAL_BITRATE, GCC_MAX_BITRATE, GCC_MIN_BITRATE, Gcc,
        NackGeneratorBuilder, NackResponderBuilder, PacerBuilder, PacketReport, Slot,
    },
    media_stream::MediaStreamTrack,
    rtp_transceiver::rtp_sender::{
        RTCRtpCodec, RTCRtpCodingParameters, RTCRtpEncodingParameters, RTCRtpRtxParameters,
        RtpCodecKind,
    },
};
use tokio::sync::{mpsc, watch};
use webrtc::{
    media_stream::track_remote::TrackRemote,
    peer_connection::{
        CongestionFeedback, MediaEngine, PeerConnection, PeerConnectionBuilder,
        PeerConnectionEventHandler, RTCConfigurationBuilder, RTCIceGatheringState, RTCIceServer,
        RTCIceTransportPolicy, RTCPeerConnectionState, RTCSessionDescription, Registry,
        SettingEngineBuilder, configure_congestion_control, register_default_interceptors,
        turn_tls::{TurnTlsConfig, TurnTlsTrust, rustls},
    },
};

pub const NEGOTIATION_TIMEOUT: Duration = Duration::from_secs(10);
pub const OPUS_PAYLOAD: u8 = 111;
pub(crate) const H264_PAYLOAD: u8 = 102;
const H264_RTX_PAYLOAD: u8 = 121;

pub(crate) fn initialize_tls() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    }
}

#[derive(Clone)]
pub struct MediaNetwork {
    pub bind_ip: IpAddr,
    pub ice_servers: Vec<RTCIceServer>,
    pub relay_only: bool,
}

impl Default for MediaNetwork {
    fn default() -> Self {
        Self {
            bind_ip: Ipv4Addr::LOCALHOST.into(),
            ice_servers: Vec::new(),
            relay_only: false,
        }
    }
}

impl MediaNetwork {
    pub fn from_env() -> Result<Self> {
        let mut network = Self::default();
        if let Ok(address) = std::env::var("RELAY_MEDIA_IP") {
            network.bind_ip = address.parse().context("invalid RELAY_MEDIA_IP")?;
        }
        if let Ok(url) = std::env::var("RELAY_ICE_URL") {
            network.ice_servers.push(RTCIceServer {
                urls: vec![url],
                username: std::env::var("RELAY_ICE_USERNAME").unwrap_or_default(),
                credential: std::env::var("RELAY_ICE_CREDENTIAL").unwrap_or_default(),
            });
        }
        network.relay_only = std::env::var("RELAY_ICE_RELAY_ONLY").as_deref() == Ok("1");
        Ok(network)
    }

    pub fn use_turn(&mut self, turn: relay_protocol::control::VoiceTurnCredentials) {
        self.ice_servers.retain_mut(|server| {
            server.urls.retain(|url| !is_turn(url));
            !server.urls.is_empty()
        });
        self.ice_servers.push(RTCIceServer {
            urls: vec![turn.url],
            username: turn.username,
            credential: turn.credential,
        });
    }

    pub fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            !self.relay_only
                || self
                    .ice_servers
                    .iter()
                    .flat_map(|server| &server.urls)
                    .any(|url| is_turn(url)),
            "relay-only ICE requires a TURN URL"
        );
        Ok(())
    }
}

fn is_turn(url: &str) -> bool {
    url.starts_with("turn:") || url.starts_with("turns:")
}

pub struct PeerEvents {
    pub tracks: mpsc::Receiver<Arc<dyn TrackRemote>>,
    pub state: watch::Receiver<RTCPeerConnectionState>,
    pub gathering: watch::Receiver<u64>,
    pub estimated_bitrate: Arc<AtomicU64>,
}

struct ObservedGcc {
    estimator: Gcc,
    bitrate: Arc<AtomicU64>,
}

impl BandwidthEstimator for ObservedGcc {
    fn on_reports(&mut self, now: Instant, reports: &[PacketReport]) {
        self.estimator.on_reports(now, reports);
        if !reports.is_empty() {
            self.bitrate
                .store(self.estimator.target_bitrate() as u64, Relaxed);
        }
    }

    fn target_bitrate(&self) -> f64 {
        self.estimator.target_bitrate()
    }

    fn handle_timeout(&mut self, now: Instant) {
        self.estimator.handle_timeout(now);
    }

    fn poll_timeout(&self) -> Option<Instant> {
        self.estimator.poll_timeout()
    }
}

struct Handler {
    tracks: mpsc::Sender<Arc<dyn TrackRemote>>,
    state: watch::Sender<RTCPeerConnectionState>,
    gathering: watch::Sender<u64>,
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Handler {
    async fn on_track(&self, track: Arc<dyn TrackRemote>) {
        let _ = self.tracks.try_send(track);
    }

    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        self.state.send_replace(state);
    }

    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        if state == RTCIceGatheringState::Complete {
            self.gathering.send_modify(|generation| *generation += 1);
        }
    }
}

pub async fn create_peer(
    network: &MediaNetwork,
    video: bool,
    max_outgoing_voice_tracks: usize,
) -> Result<(Arc<dyn PeerConnection>, PeerEvents)> {
    network.validate()?;
    initialize_tls();
    let mut media = MediaEngine::default();
    media.register_codec(
        rtc::rtp_transceiver::rtp_sender::RTCRtpCodecParameters {
            rtp_codec: opus_codec(),
            payload_type: OPUS_PAYLOAD,
        },
        RtpCodecKind::Audio,
    )?;
    if video {
        media.register_codec(
            rtc::rtp_transceiver::rtp_sender::RTCRtpCodecParameters {
                rtp_codec: h264_codec(),
                payload_type: H264_PAYLOAD,
            },
            RtpCodecKind::Video,
        )?;
        media.register_codec(
            rtc::rtp_transceiver::rtp_sender::RTCRtpCodecParameters {
                rtp_codec: RTCRtpCodec {
                    mime_type: "video/rtx".into(),
                    clock_rate: 90_000,
                    sdp_fmtp_line: format!("apt={H264_PAYLOAD}"),
                    ..Default::default()
                },
                payload_type: H264_RTX_PAYLOAD,
            },
            RtpCodecKind::Video,
        )?;
    }
    let mut registry = register_default_interceptors(Registry::new(), &mut media)?;
    if video {
        registry = registry
            .with(
                Slot::NackGenerator,
                NackGeneratorBuilder::new()
                    .with_interval(Duration::from_millis(20))
                    .build(),
            )
            .with(
                Slot::NackResponder,
                NackResponderBuilder::new().with_size(128).build(),
            )
            .with(Slot::from(14_000), KeyframeFeedback::default());
    }
    // A loopback-only socket without ICE servers never traverses a WAN.
    // Seed both the pacer and publisher before the first TWCC report.
    let local_video = video && network.bind_ip.is_loopback() && network.ice_servers.is_empty();
    // 10 Mbps screen + 4.5 Mbps camera, packet overhead and voice.
    const VIDEO_CEILING: u64 = 18_000_000;
    let initial_video = if local_video {
        VIDEO_CEILING
    } else {
        1_100_000
    };
    let estimated_bitrate = Arc::new(AtomicU64::new(if local_video { initial_video } else { 0 }));
    let estimator = if video {
        Gcc::new(initial_video as f64, 32_000., VIDEO_CEILING as f64)
    } else {
        // Allow 64 kbps of Opus plus packet overhead per source until feedback arrives.
        let initial = (80_000.0 * max_outgoing_voice_tracks as f64).max(GCC_INITIAL_BITRATE);
        Gcc::new(initial, GCC_MIN_BITRATE, GCC_MAX_BITRATE)
    };
    let initial_rate = estimator.target_bitrate();
    let registry = configure_congestion_control(
        registry,
        ObservedGcc {
            estimator,
            bitrate: estimated_bitrate.clone(),
        },
        CongestionFeedback::Twcc,
        &mut media,
    )?;
    // rtc 0.21 installs a fixed 1 Mbps pacer and only signals rate *changes*.
    // A steady estimate would otherwise leave audio behind seconds of video.
    let registry = registry.with(
        Slot::Pacer,
        PacerBuilder::new()
            .with_target_bitrate(initial_rate)
            .with_queue_limit(192)
            .build(),
    );
    let (tracks, track_events) = mpsc::channel(32);
    let (state, state_events) = watch::channel(RTCPeerConnectionState::New);
    let (gathering, gathering_events) = watch::channel(0);
    let config = RTCConfigurationBuilder::default()
        .with_ice_servers(network.ice_servers.clone())
        .with_ice_transport_policy(if network.relay_only {
            RTCIceTransportPolicy::Relay
        } else {
            RTCIceTransportPolicy::All
        })
        .build();
    let mut settings =
        SettingEngineBuilder::new().with_discard_local_candidates_during_ice_restart(true);
    if network
        .ice_servers
        .iter()
        .flat_map(|server| &server.urls)
        .any(|url| url.starts_with("turns:"))
    {
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        settings =
            settings.with_turn_tls(TurnTlsConfig::new(TurnTlsTrust::Roots(Arc::new(roots)))?);
    }
    let peer = PeerConnectionBuilder::new()
        .with_configuration(config)
        .with_setting_engine(settings.build())
        .with_media_engine(media)
        .with_interceptor_registry(registry)
        .with_handler(Arc::new(Handler {
            tracks,
            state,
            gathering,
        }))
        .with_udp_addrs(vec![SocketAddr::new(network.bind_ip, 0)])
        .build()
        .await?;
    Ok((
        Arc::new(peer),
        PeerEvents {
            tracks: track_events,
            state: state_events,
            gathering: gathering_events,
            estimated_bitrate,
        },
    ))
}

fn opus_codec() -> RTCRtpCodec {
    RTCRtpCodec {
        mime_type: "audio/opus".into(),
        clock_rate: 48_000,
        channels: 2,
        sdp_fmtp_line: "minptime=20;useinbandfec=1".into(),
        rtcp_feedback: Vec::new(),
    }
}

pub fn audio_track(stream: String) -> MediaStreamTrack {
    MediaStreamTrack::new(
        stream.clone(),
        format!("{stream}-voice"),
        "Voice".into(),
        RtpCodecKind::Audio,
        vec![RTCRtpEncodingParameters {
            rtp_coding_parameters: RTCRtpCodingParameters {
                ssrc: Some(rand::random_range(1..=u32::MAX)),
                ..Default::default()
            },
            codec: opus_codec(),
            ..Default::default()
        }],
    )
}

fn h264_codec() -> RTCRtpCodec {
    RTCRtpCodec {
        mime_type: "video/H264".into(),
        clock_rate: 90_000,
        channels: 0,
        sdp_fmtp_line: "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e02a"
            .into(),
        rtcp_feedback: Vec::new(),
    }
}

pub(crate) fn video_track(stream: String, id: String) -> MediaStreamTrack {
    let ssrc = rand::random_range(1..(1_u32 << 31));
    MediaStreamTrack::new(
        stream,
        id,
        "Video".into(),
        RtpCodecKind::Video,
        vec![RTCRtpEncodingParameters {
            rtp_coding_parameters: RTCRtpCodingParameters {
                ssrc: Some(ssrc),
                rtx: Some(RTCRtpRtxParameters {
                    ssrc: ssrc | (1_u32 << 31),
                }),
                ..Default::default()
            },
            codec: h264_codec(),
            ..Default::default()
        }],
    )
}

pub async fn local_sdp(
    peer: &dyn PeerConnection,
    events: &mut PeerEvents,
    sdp: RTCSessionDescription,
) -> Result<String> {
    let previous = peer.current_local_description().await;
    let gathering = previous
        .as_ref()
        .is_none_or(|description| ice_ufrag(&description.sdp) != ice_ufrag(&sdp.sdp));
    let generation = *events.gathering.borrow();
    peer.set_local_description(sdp).await?;
    if gathering {
        tokio::time::timeout(
            NEGOTIATION_TIMEOUT,
            events.gathering.wait_for(|current| *current != generation),
        )
        .await
        .context("ICE candidate gathering timed out")??;
    }
    Ok(peer
        .local_description()
        .await
        .context("missing local session description")?
        .sdp)
}

fn ice_ufrag(sdp: &str) -> Option<&str> {
    sdp.lines()
        .find_map(|line| line.strip_prefix("a=ice-ufrag:"))
}
