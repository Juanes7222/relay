use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use rtc::rtp_transceiver::rtp_sender::RtpCodecKind;
use webrtc::peer_connection::{
    MediaEngine, PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler,
};

struct StartupCheckHandler;

impl PeerConnectionEventHandler for StartupCheckHandler {}

pub async fn check() -> Result<()> {
    let mut media_engine = MediaEngine::default();
    media_engine
        .register_default_codecs()
        .context("could not register WebRTC codecs")?;
    let peer = PeerConnectionBuilder::new()
        .with_media_engine(media_engine)
        .with_handler(Arc::new(StartupCheckHandler))
        .with_udp_addrs(vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))])
        .build()
        .await
        .context("could not initialize a loopback WebRTC peer")?;

    let offer = async {
        peer.add_transceiver_from_kind(RtpCodecKind::Audio, None)
            .await?;
        peer.create_offer(None).await
    }
    .await;
    let closed = peer.close().await;

    let offer = offer.context("could not create the WebRTC audio offer")?;
    closed.context("could not close the loopback WebRTC peer")?;
    ensure!(
        offer.sdp.lines().any(|line| {
            line.strip_prefix("a=rtpmap:")
                .and_then(|mapping| mapping.split_once(' '))
                .is_some_and(|(_, codec)| codec.eq_ignore_ascii_case("opus/48000/2"))
        }),
        "the WebRTC audio offer does not advertise Opus"
    );
    Ok(())
}
