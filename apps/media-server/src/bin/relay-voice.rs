use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use relay_media_server::{
    MediaNetwork, ProcessingOptions,
    admission::{AdmissionError, GrantProvider},
    client::VoiceSession,
    devices::{self, AudioControls, AudioSettings, DeviceSelection},
};
use tokio::sync::{mpsc, watch};
use webrtc::peer_connection::RTCPeerConnectionState;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let mut args = std::env::args().skip(1);
    let url = args
        .next()
        .context("usage: relay-voice URL [--microphone | --input ID] [--output ID] [--aec] [--no-dsp] [--dtx] [--ptt] [--interactive], or relay-voice --list-devices")?;
    if url == "--list-devices" {
        for device in devices::list_devices()? {
            println!(
                "{}  {}  input={} output={}",
                device.id, device.name, device.input, device.output
            );
        }
        return Ok(());
    }
    let mut options = AudioSettings::default();
    let mut interactive = false;
    let mut push_to_talk = false;
    while let Some(option) = args.next() {
        match option.as_str() {
            "--microphone" => options.input = DeviceSelection::Default,
            "--input" => {
                options.input =
                    DeviceSelection::Fixed(args.next().context("expected input ID")?.parse()?)
            }
            "--output" => {
                options.output =
                    DeviceSelection::Fixed(args.next().context("expected output ID")?.parse()?)
            }
            "--no-dsp" => options.processing = ProcessingOptions::BYPASS,
            "--aec" => options.processing.echo_cancellation = true,
            "--dtx" => options.processing.opus_dtx = true,
            "--ptt" => push_to_talk = true,
            "--interactive" => interactive = true,
            _ => anyhow::bail!("unrecognized voice option"),
        }
    }
    let controls = Arc::new(AudioControls::new(options));
    controls.set_push_to_talk(push_to_talk);
    if interactive {
        start_commands(controls.clone());
    }
    let credentials = Credentials::from_env(&url)?;
    let network = MediaNetwork::from_env()?;
    let mut retry = 0_u32;
    let exit = tokio::signal::ctrl_c();
    tokio::pin!(exit);

    loop {
        let connected = tokio::select! {
            signal = &mut exit => return Ok(signal?),
            result = credentials.connect(&url, &network) => result,
        };
        match connected {
            Ok((mut session, packets)) => {
                let ready = tokio::select! {
                    signal = &mut exit => return Ok(signal?),
                    result = session.wait_connected() => result,
                };
                if ready.is_ok() {
                    controls.set_connected(true);
                    tracing::info!("voice connected");
                    let started = Instant::now();
                    let stop = Arc::new(AtomicBool::new(false));
                    let device_stop = stop.clone();
                    let (output, mut encoded) = mpsc::channel(3);
                    let (quality, quality_changes) = watch::channel(Default::default());
                    let device_controls = controls.clone();
                    let mut audio = tokio::task::spawn_blocking(move || {
                        devices::run(
                            device_controls,
                            packets,
                            output,
                            quality_changes,
                            device_stop,
                        )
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
                                if controls.transmit_revision() == Some(frame.permission) && session.state() == RTCPeerConnectionState::Connected {
                                    let skipped = previous_frame.map_or(0, |last| frame.frame_number.saturating_sub(last + 1).min(500) as u16);
                                    let sent = tokio::time::timeout(Duration::from_millis(20), session.publish_after_gap(frame.opus, skipped)).await;
                                    if matches!(sent, Ok(Ok(()))) { previous_frame = Some(frame.frame_number); }
                                }
                            }
                            _ = heartbeat.tick() => match session.state() {
                                RTCPeerConnectionState::Connected => {
                                    session.set_audio_state(controls.voice_state());
                                    if disconnected.take().is_some() {
                                        controls.set_connected(true);
                                        tracing::info!("voice media path recovered");
                                    }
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
                                    controls.set_connected(false);
                                    if disconnected.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(18) {
                                        break None;
                                    }
                                }
                            }
                        }
                    };
                    controls.set_connected(false);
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
                if matches!(
                    error.downcast_ref::<AdmissionError>(),
                    Some(AdmissionError::Denied)
                ) || error.chain().any(|cause| {
                    matches!(
                        cause.downcast_ref::<tokio_tungstenite::tungstenite::Error>(),
                        Some(tokio_tungstenite::tungstenite::Error::Http(response))
                            if response.status().is_client_error()
                                && !matches!(response.status().as_u16(), 409 | 429)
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

enum Credentials {
    Development(String),
    Account(GrantProvider),
}

impl Credentials {
    fn from_env(url: &str) -> Result<Self> {
        if std::env::var("RELAY_MEDIA_DEV").as_deref() == Ok("1") {
            let token = std::env::var("RELAY_MEDIA_TOKEN").context("set RELAY_MEDIA_TOKEN")?;
            return Ok(Self::Development(token));
        }
        let room = url
            .rsplit('/')
            .next()
            .context("missing voice room ID")?
            .parse()
            .context("expected voice channel UUID at the end of the signaling URL")?;
        let origin = std::env::var("RELAY_CONTROL_ORIGIN").context("set RELAY_CONTROL_ORIGIN")?;
        let token = std::env::var("RELAY_SESSION_TOKEN").context("set RELAY_SESSION_TOKEN")?;
        let community = std::env::var("RELAY_COMMUNITY_ID")
            .context("set RELAY_COMMUNITY_ID")?
            .parse()
            .context("invalid community UUID")?;
        Ok(Self::Account(GrantProvider::new(
            &origin, token, community, room,
        )?))
    }

    async fn connect(
        &self,
        url: &str,
        network: &MediaNetwork,
    ) -> Result<(
        VoiceSession,
        mpsc::Receiver<relay_media_server::client::VoicePacket>,
    )> {
        match self {
            Self::Development(token) => VoiceSession::connect(url, token, network).await,
            Self::Account(account) => VoiceSession::connect_account(url, account, network).await,
        }
    }
}

fn start_commands(controls: Arc<AudioControls>) {
    use std::io::BufRead;

    println!(
        "Voice controls: mute/unmute, deafen/undeafen, press/release, volume USER GAIN, input ID/off, output ID/default/off, status"
    );
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let command = line.split_whitespace().collect::<Vec<_>>();
            match command.as_slice() {
                ["mute"] => controls.set_muted(true),
                ["unmute"] => controls.set_muted(false),
                ["deafen"] => controls.set_deafened(true),
                ["undeafen"] => controls.set_deafened(false),
                ["press"] => controls.set_talk_key(true),
                ["release"] => controls.set_talk_key(false),
                ["volume", user, gain] => {
                    if let Ok(gain) = gain.parse() {
                        controls.set_gain(user, gain);
                    }
                }
                ["input", id] => {
                    if let Some(device) = selection(id) {
                        controls.set_input(device);
                    }
                }
                ["output", id] => {
                    if let Some(device) = selection(id) {
                        controls.set_output(device);
                    }
                }
                ["status"] => println!("{:?}", *controls.state().borrow()),
                _ => eprintln!("Unrecognized voice command"),
            }
        }
        controls.set_talk_key(false);
    });
}

fn selection(value: &str) -> Option<DeviceSelection> {
    match value {
        "off" => Some(DeviceSelection::Disabled),
        "default" => Some(DeviceSelection::Default),
        id => id.parse().ok().map(DeviceSelection::Fixed),
    }
}
