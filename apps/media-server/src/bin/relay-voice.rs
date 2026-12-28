use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use relay_media_server::{MediaNetwork, client::VoiceSession, devices};
use tokio::sync::{mpsc, watch};
use webrtc::peer_connection::RTCPeerConnectionState;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let mut args = std::env::args().skip(1);
    let url = args
        .next()
        .context("usage: relay-voice ws://127.0.0.1:8081/voice/ROOM [--microphone]")?;
    let microphone = match args.next().as_deref() {
        None => false,
        Some("--microphone") => true,
        Some(_) => anyhow::bail!("expected --microphone or no option"),
    };
    ensure!(args.next().is_none(), "unexpected voice client argument");
    let token = std::env::var("RELAY_MEDIA_TOKEN").context("set RELAY_MEDIA_TOKEN")?;
    let network = MediaNetwork::from_env()?;
    let mut retry = 0_u32;
    let exit = tokio::signal::ctrl_c();
    tokio::pin!(exit);

    loop {
        let connected = tokio::select! {
            signal = &mut exit => return Ok(signal?),
            result = VoiceSession::connect(&url, &token, &network) => result,
        };
        match connected {
            Ok((mut session, packets)) => {
                let ready = tokio::select! {
                    signal = &mut exit => return Ok(signal?),
                    result = session.wait_connected() => result,
                };
                if ready.is_ok() {
                    tracing::info!(microphone, "voice connected");
                    let started = Instant::now();
                    let stop = Arc::new(AtomicBool::new(false));
                    let device_stop = stop.clone();
                    let (output, mut encoded) = mpsc::channel(3);
                    let (quality, quality_changes) = watch::channel(Default::default());
                    let mut audio = tokio::task::spawn_blocking(move || {
                        devices::run(microphone, packets, output, quality_changes, device_stop)
                    });
                    let mut heartbeat = tokio::time::interval(Duration::from_millis(250));
                    let mut diagnostics = Instant::now();
                    let mut disconnected = None;
                    let mut previous_frame = None;
                    let mut worker_joined = false;
                    let ended = loop {
                        tokio::select! {
                            signal = &mut exit => break Some(signal.map_err(anyhow::Error::from)),
                            result = &mut audio => {
                                worker_joined = true;
                                match result.context("audio worker failed").and_then(|result| result) {
                                    Ok(()) => break None,
                                    Err(error) => break Some(Err(error)),
                                }
                            },
                            Some(frame) = encoded.recv() => {
                                if session.state() == RTCPeerConnectionState::Connected {
                                    let skipped = previous_frame.map_or(0, |last| frame.frame_number.saturating_sub(last + 1).min(500) as u16);
                                    let sent = tokio::time::timeout(Duration::from_millis(20), session.publish_after_gap(frame.opus, skipped)).await;
                                    if matches!(sent, Ok(Ok(()))) { previous_frame = Some(frame.frame_number); }
                                }
                            }
                            _ = heartbeat.tick() => match session.state() {
                                RTCPeerConnectionState::Connected => {
                                    disconnected = None;
                                    if diagnostics.elapsed() >= Duration::from_secs(5) {
                                        if let Ok(network) = tokio::time::timeout(Duration::from_secs(1), session.stats()).await {
                                            quality.send_replace(network);
                                            tracing::info!(?network, "voice transport statistics");
                                        }
                                        diagnostics = Instant::now();
                                    }
                                }
                                RTCPeerConnectionState::Closed | RTCPeerConnectionState::Failed => break None,
                                _ => {
                                    if disconnected.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(4) {
                                        break None;
                                    }
                                }
                            }
                        }
                    };
                    stop.store(true, Relaxed);
                    session.close().await;
                    if !worker_joined {
                        audio.await??;
                    }
                    if let Some(result) = ended {
                        return result;
                    }
                    if started.elapsed() > Duration::from_secs(10) {
                        retry = 0;
                    }
                } else {
                    session.close().await;
                }
            }
            Err(error) => {
                if error.chain().any(|cause| {
                    matches!(
                        cause.downcast_ref::<tokio_tungstenite::tungstenite::Error>(),
                        Some(tokio_tungstenite::tungstenite::Error::Http(response))
                            if response.status().is_client_error()
                    )
                }) {
                    return Err(error);
                }
            }
        }

        let cap = (500_u64 << retry.min(6)).min(30_000);
        let jitter = Duration::from_millis(rand::random_range(0..=cap));
        tracing::info!(delay_ms = jitter.as_millis(), "reconnecting voice");
        tokio::select! {
            signal = &mut exit => return Ok(signal?),
            _ = tokio::time::sleep(jitter) => {}
        }
        retry = retry.saturating_add(1);
    }
}
