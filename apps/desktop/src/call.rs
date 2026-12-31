use std::{
    net::{IpAddr, Ipv4Addr},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use iced::Task;
use relay_media_server::{
    MediaNetwork,
    admission::{AdmissionError, GrantProvider},
    client::{DirectCallError, MissingVoiceEndpoint, NetworkStats, VoiceSession},
    devices::{self, AudioControls, AudioState},
};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use crate::{Message, cache::Profile, video};

#[derive(Clone)]
pub enum Event {
    Joining,
    WaitingForPeer,
    Connected,
    Recovering,
    Stats(Box<AudioState>, Option<(Instant, NetworkStats)>),
    Roster {
        snapshot: relay_protocol::v1::VoiceRoster,
        initial: bool,
    },
    Video(video::Event),
    Ended(&'static str),
}

pub struct Call {
    pub id: u64,
    pub channel: Uuid,
    pub mode: Mode,
    pub controls: Arc<AudioControls>,
    pub video: watch::Sender<video::Request>,
    state: watch::Sender<CallState>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Group,
    Direct,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CallState {
    Visible,
    Background,
    Stopped,
}

impl Call {
    pub fn set_visible(&self, visible: bool) {
        let next = if visible {
            CallState::Visible
        } else {
            CallState::Background
        };
        self.state.send_if_modified(|state| {
            if *state == next {
                return false;
            }
            *state = next;
            true
        });
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        self.controls.set_connected(false);
        self.state.send_replace(CallState::Stopped);
    }
}

pub fn start(
    id: u64,
    profile: &Profile,
    secret: String,
    community: Uuid,
    channel: Uuid,
    controls: Arc<AudioControls>,
    mode: Mode,
) -> anyhow::Result<(Call, Task<Message>)> {
    let (state, stopping) = watch::channel(CallState::Visible);
    let (video, _) = watch::channel(video::Request::default());
    let (events, incoming) = mpsc::channel(12);
    let stream = futures_util::stream::unfold(incoming, move |mut incoming| async move {
        incoming
            .recv()
            .await
            .map(|event| (Message::Call(id, event), incoming))
    })
    .chain(futures_util::stream::iter([Message::CallStopped(id)]));
    let runner = match mode {
        Mode::Group => {
            let url = relay_client_sdk::control::voice_room_url(&profile.voice_origin, channel)?;
            let provider = GrantProvider::new(&profile.origin, secret, community, channel)?;
            Task::future(run(
                url,
                provider,
                controls.clone(),
                stopping,
                events,
                video.clone(),
            ))
        }
        Mode::Direct => {
            let control = relay_client_sdk::control::Control::new(&profile.origin)?;
            let url = control.direct_call_url(community, channel);
            Task::future(run_direct(
                url,
                secret,
                controls.clone(),
                stopping,
                events,
                video.subscribe(),
            ))
        }
    };
    let task = Task::batch([Task::run(stream, std::convert::identity), runner.discard()]);
    Ok((
        Call {
            id,
            channel,
            mode,
            controls,
            state,
            video,
        },
        task,
    ))
}

async fn stopped(stop: &mut watch::Receiver<CallState>) {
    let _ = stop.wait_for(|value| *value == CallState::Stopped).await;
}

async fn run_direct(
    url: String,
    token: String,
    controls: Arc<AudioControls>,
    mut stopping: watch::Receiver<CallState>,
    events: mpsc::Sender<Event>,
    video: watch::Receiver<video::Request>,
) {
    let bind = match std::env::var_os("RELAY_DIRECT_MEDIA_IP") {
        Some(value) => value
            .to_str()
            .and_then(|value| value.parse::<IpAddr>().ok()),
        None => Some(Ipv4Addr::UNSPECIFIED.into()),
    };
    let Some(bind) = bind else {
        let _ = events
            .send(Event::Ended(
                "Set RELAY_DIRECT_MEDIA_IP to a local LAN or VPN address.",
            ))
            .await;
        return;
    };
    let _ = events.send(Event::WaitingForPeer).await;
    let result = tokio::select! {
        _ = stopped(&mut stopping) => return,
        result = VoiceSession::connect_direct(&url, &token, bind) => result,
    };
    let explanation = match result {
        Ok((mut session, packets)) => {
            let _ = events.send(Event::Joining).await;
            let ready = tokio::select! {
                _ = stopped(&mut stopping) => { session.close().await; return; }
                result = session.wait_connected() => result.is_ok(),
            };
            if ready {
                if !active(session, packets, &controls, &mut stopping, &events, video).await {
                    return;
                }
                "The direct call ended. Check your connection and channel access before rejoining."
            } else {
                session.close().await;
                "Could not connect directly. Check the LAN or VPN connection, or join the group call."
            }
        }
        Err(error) if error.is::<MissingVoiceEndpoint>() => {
            "Direct calls are unavailable for this channel. Check server support and channel permissions."
        }
        Err(error) => match error
            .downcast_ref::<DirectCallError>()
            .map(|error| error.0.as_str())
        {
            Some("direct_call_full") => {
                "Two participants are already in the direct call. Join the group call instead."
            }
            Some("direct_call_already_joined") => "This account already has a direct call open.",
            Some("direct_call_access_ended") => {
                "Direct call access ended. Check your session and channel permissions."
            }
            Some("direct_peer_left") => "The other participant left the direct call.",
            _ => {
                "Could not set up the direct call. Check the server connection and try joining again."
            }
        },
    };
    let _ = events.send(Event::Ended(explanation)).await;
}

async fn run(
    url: String,
    provider: GrantProvider,
    controls: Arc<AudioControls>,
    mut stopping: watch::Receiver<CallState>,
    events: mpsc::Sender<Event>,
    video: watch::Sender<video::Request>,
) {
    let Ok(mut network) = MediaNetwork::from_env() else {
        let _ = events
            .send(Event::Ended("Check the local voice network settings."))
            .await;
        return;
    };
    if !url.starts_with("ws://127.0.0.1")
        && !url.starts_with("ws://localhost")
        && !url.starts_with("ws://[::1]")
        && std::env::var_os("RELAY_MEDIA_IP").is_none()
    {
        network.bind_ip = std::net::Ipv4Addr::UNSPECIFIED.into();
    }
    let mut attempt = 0;
    loop {
        let _ = events
            .send(if attempt == 0 {
                Event::Joining
            } else {
                Event::Recovering
            })
            .await;
        let result = tokio::select! {
            _ = stopped(&mut stopping) => return,
            result = VoiceSession::connect_account_with_video(&url, &provider, &network) => result,
        };
        let failure = match result {
            Ok((mut session, packets)) => {
                let ready = tokio::select! {
                    _ = stopped(&mut stopping) => { session.close().await; return; }
                    result = session.wait_connected() => result.is_ok(),
                };
                if ready {
                    let started = Instant::now();
                    let keep = active(
                        session,
                        packets,
                        &controls,
                        &mut stopping,
                        &events,
                        video.subscribe(),
                    )
                    .await;
                    video.send_modify(|request| {
                        request.capture = [None, None];
                        request.watching.clear();
                        request.overlay_cameras.clear();
                    });
                    let _ = events
                        .send(Event::Video(video::Event::Available(false)))
                        .await;
                    if !keep {
                        return;
                    }
                    if started.elapsed() > Duration::from_secs(10) {
                        attempt = 0;
                    }
                    "The media connection was interrupted. Try joining the room again."
                } else {
                    session.close().await;
                    "Signaling connected, but audio and video could not reach the media server. Check its ICE and TURN configuration."
                }
            }
            Err(error)
                if matches!(
                    error.downcast_ref::<AdmissionError>(),
                    Some(AdmissionError::Denied)
                ) =>
            {
                let _ = events
                    .send(Event::Ended(
                        "Voice access ended. Check your session and channel permissions.",
                    ))
                    .await;
                return;
            }
            Err(error) if error.is::<MissingVoiceEndpoint>() => {
                let _ = events.send(Event::Ended("This server has no voice WebSocket endpoint. Ask the server operator to enable voice and video.")).await;
                return;
            }
            Err(error) if error.is::<AdmissionError>() => {
                "The server did not issue a voice grant. Ask the server operator to check media authorization."
            }
            Err(_) => {
                "Could not connect to the voice service. Check the media server URL and availability."
            }
        };
        const MAX_ATTEMPTS: u32 = 4;
        if attempt + 1 >= MAX_ATTEMPTS {
            let _ = events.send(Event::Ended(failure)).await;
            return;
        }
        let ceiling = (500_u64 << attempt.min(6)).min(30_000);
        attempt = (attempt + 1).min(6);
        tokio::select! {
            _ = stopped(&mut stopping) => return,
            _ = tokio::time::sleep(Duration::from_millis(rand::random_range(0..=ceiling))) => {}
        }
    }
}

async fn active(
    mut session: VoiceSession,
    packets: mpsc::Receiver<relay_media_server::client::VoicePacket>,
    controls: &Arc<AudioControls>,
    stopping: &mut watch::Receiver<CallState>,
    events: &mpsc::Sender<Event>,
    video_request: watch::Receiver<video::Request>,
) -> bool {
    controls.set_connected(true);
    let _ = events.send(Event::Connected).await;
    let stop_audio = Arc::new(AtomicBool::new(false));
    let (output, mut encoded) = mpsc::channel::<devices::CapturedVoice>(3);
    let (quality, receiver) = watch::channel(NetworkStats {
        estimated_uplink_bps: session.estimated_uplink_bps(),
        ..NetworkStats::default()
    });
    let (stop_video, video_stopping) = watch::channel(false);
    let video_worker = session.take_video().map(|video| {
        tokio::spawn(video::run(
            video,
            video_request,
            quality.subscribe(),
            controls.state(),
            events.clone(),
            video_stopping,
        ))
    });
    let stop = stop_audio.clone();
    let controls_for_audio = controls.clone();
    let mut worker = tokio::task::spawn_blocking(move || {
        devices::run(controls_for_audio, packets, output, receiver, stop)
    });
    let audio = controls.state();
    let mut roster = session.voice_roster();
    let mut roster_pending = true;
    let mut initial = true;
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut network = None;
    let mut refresh = Instant::now();
    let mut reports = futures_util::stream::FuturesUnordered::new();
    let mut last_frame: Option<u64> = None;
    let mut degraded = None;
    let mut joined = false;
    let retry = loop {
        tokio::select! {
            _ = stopped(stopping) => break false,
            changed = roster.changed(), if !roster_pending => {
                if changed.is_err() {
                    break true;
                }
                roster_pending = true;
            }
            // Coalesce updates while the UI is busy without blocking audio publication.
            permit = events.reserve(), if roster_pending => {
                let Ok(permit) = permit else { break false };
                let snapshot = roster.borrow_and_update().clone();
                permit.send(Event::Roster { snapshot, initial });
                initial = false;
                roster_pending = false;
            }
            outcome = &mut worker => {
                joined = true;
                if !matches!(outcome, Ok(Ok(()))) {
                    let _ = events.send(Event::Ended("The audio worker stopped. Check your selected devices.")).await;
                    break false;
                }
                break true;
            }
            Some(frame) = encoded.recv() => {
                if controls.transmit_revision() == Some(frame.permission) && session.media_connected() {
                    let missed = last_frame.map_or(0, |last| frame.frame_number.saturating_sub(last + 1).min(500) as u16);
                    let sent = tokio::time::timeout(Duration::from_millis(20), session.publish_after_gap(frame.opus, missed)).await;
                    if matches!(sent, Ok(Ok(()))) { last_frame = Some(frame.frame_number); }
                }
            }
            Some(Ok(stats)) = reports.next(), if !reports.is_empty() => {
                if session.media_connected() {
                    quality.send_replace(stats);
                    network = Some((Instant::now(), stats));
                }
            }
            _ = tick.tick() => {
                session.set_audio_state(controls.voice_state());
                if session.media_connected() {
                    if degraded.take().is_some() {
                        controls.set_connected(true);
                        let _ = events.try_send(Event::Connected);
                    }
                    if video_worker.is_some() {
                        let estimate = session.estimated_uplink_bps();
                        quality.send_if_modified(|stats| {
                            let changed = stats.estimated_uplink_bps != estimate;
                            stats.estimated_uplink_bps = estimate;
                            changed
                        });
                    }
                    // Keep forwarding 20 ms audio frames while diagnostics run.
                    if reports.is_empty() && Instant::now() >= refresh {
                        reports.push(tokio::time::timeout(Duration::from_millis(250), session.stats()));
                        refresh = Instant::now() + Duration::from_secs(3);
                    }
                    if *stopping.borrow() == CallState::Visible {
                        let _ = events.try_send(Event::Stats(Box::new(audio.borrow().clone()), network));
                    }
                } else {
                    controls.set_connected(false);
                    network = None;
                    if degraded.is_none() { let _ = events.try_send(Event::Recovering); }
                    if degraded.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(18) { break true; }
                }
            }
        }
    };
    drop(reports);
    controls.set_connected(false);
    stop_audio.store(true, Ordering::Relaxed);
    stop_video.send_replace(true);
    if let Some(worker) = video_worker {
        let _ = worker.await;
    }
    session.close().await;
    if !joined {
        let _ = worker.await;
    }
    retry
}
