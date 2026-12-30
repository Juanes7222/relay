use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use iced::widget::image::Handle;
use relay_media_server::{
    client::NetworkStats,
    devices::AudioState,
    video::{
        AvSync, IncomingVideo, SourceKind, VideoPublisher, VideoSession,
        codec::{self, PreferredDecoder, PreferredEncoder, Quality, RgbaFrame},
    },
};
use relay_protocol::v1::{VideoCatalog, VideoIntent};
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
};

use crate::call::Event as CallEvent;

use super::{
    AudioMode, Event, Request, Selection,
    cadence::Cadence,
    platform::{self, Capture},
};

const PREVIEW: Quality = Quality {
    width: 480,
    height: 270,
    fps: 8,
    bps: 0,
};

pub async fn run(
    mut session: VideoSession,
    request: watch::Receiver<Request>,
    network: watch::Receiver<NetworkStats>,
    audio: watch::Receiver<AudioState>,
    events: mpsc::Sender<CallEvent>,
    mut stop: watch::Receiver<bool>,
) {
    let _ = events.send(CallEvent::Video(Event::Available(true))).await;
    let (camera, mut camera_ready) = watch::channel(None);
    let (screen, mut screen_ready) = watch::channel(None);
    let catalog = session.catalog.clone();
    let mut camera_task = Box::pin(source_worker(
        SourceKind::Camera,
        request.clone(),
        catalog.clone(),
        network.clone(),
        session.publisher.clone(),
        camera,
        events.clone(),
    ));
    let mut screen_task = Box::pin(source_worker(
        SourceKind::Screen,
        request.clone(),
        catalog.clone(),
        network.clone(),
        session.publisher.clone(),
        screen,
        events.clone(),
    ));
    let mut shared_audio = Box::pin(audio_worker(
        request.clone(),
        catalog,
        network,
        session.publisher.clone(),
        events.clone(),
    ));
    let mut request = request;
    let mut decoders = JoinSet::new();
    let mut running = HashMap::<u64, tokio::task::AbortHandle>::new();
    let mut last_intent = VideoIntent::default();
    let mut decoder_device = None;
    let mut tick = tokio::time::interval(Duration::from_millis(120));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let desired = request.borrow_and_update().clone();
        let valid: HashSet<_> = session
            .catalog
            .borrow()
            .publications
            .iter()
            .filter(|p| !p.local)
            .map(|p| p.id)
            .collect();
        let subscriptions: Vec<_> = desired
            .subscriptions()
            .filter(|id| valid.contains(id))
            .collect();
        running.retain(|id, task| {
            let keep = valid.contains(id) && !task.is_finished();
            if !keep {
                task.abort();
            }
            keep
        });
        let requested = |kind: SourceKind, ready| {
            desired.capture[kind.index()]
                .as_ref()
                .is_some_and(|s| s.live && Some(s.revision) == ready)
        };
        let intent = VideoIntent {
            camera: requested(SourceKind::Camera, *camera_ready.borrow_and_update()),
            screen: requested(SourceKind::Screen, *screen_ready.borrow_and_update()),
            screen_audio: desired.capture[SourceKind::Screen.index()]
                .as_ref()
                .is_some_and(|s| s.audio != AudioMode::Off && s.live),
            subscriptions,
        };
        if intent != last_intent {
            if intent.subscriptions.is_empty() {
                decoder_device = None;
            } else {
                decoder_device.get_or_insert_with(|| {
                    tokio::task::spawn_blocking(|| codec::prepare_hardware(false))
                });
            }
            session.set_intent_with_audio(
                intent.camera,
                intent.screen,
                intent.screen_audio,
                intent.subscriptions.clone(),
            );
            last_intent = intent;
        }
        tokio::select! {
            _ = stop.changed() => break,
            _ = &mut camera_task => break,
            _ = &mut screen_task => break,
            _ = &mut shared_audio => break,
            result = request.changed() => if result.is_err() { break; },
            _ = camera_ready.changed() => {},
            _ = screen_ready.changed() => {},
            _ = tick.tick() => {},
            result = session.catalog.changed() => {
                if result.is_err() { break; }
                let snapshot = session.catalog.borrow_and_update().clone();
                if events.send(CallEvent::Video(Event::Catalog(snapshot))).await.is_err() {
                    break;
                }
            }
            Some(track) = session.incoming.recv() => {
                let id = track.id;
                if valid.contains(&id) && !running.contains_key(&id) {
                    let task = decoders.spawn(decode(track, session.sync.clone(), audio.clone(), request.clone(), events.clone()));
                    running.insert(id, task);
                }
            }
            _ = decoders.join_next(), if !decoders.is_empty() => {}
        }
    }
    session.set_intent(false, false, Vec::new());
}

async fn audio_worker(
    mut request: watch::Receiver<Request>,
    mut catalog: watch::Receiver<VideoCatalog>,
    mut network: watch::Receiver<NetworkStats>,
    publisher: VideoPublisher,
    events: mpsc::Sender<CallEvent>,
) {
    let mut failed = None;
    loop {
        let selection = request.borrow_and_update().capture[SourceKind::Screen.index()].clone();
        if let Some(selection) = selection.filter(|selection| {
            selection.live
                && selection.audio != AudioMode::Off
                && failed != Some(selection.revision)
        }) && audio_allowed(&catalog, &network)
        {
            let result = stream_audio(
                &selection,
                &mut request,
                &mut catalog,
                &mut network,
                &publisher,
            )
            .await;
            if let Err(error) = result {
                failed = Some(selection.revision);
                let _ = events
                    .send(CallEvent::Video(Event::AudioFailed(
                        selection.revision,
                        format!("Shared audio stopped. {error}"),
                    )))
                    .await;
            }
            continue;
        }
        tokio::select! {
            result = request.changed() => if result.is_err() { return; },
            result = catalog.changed() => if result.is_err() { return; },
            result = network.changed() => if result.is_err() { return; },
        }
    }
}

fn audio_allowed(
    catalog: &watch::Receiver<VideoCatalog>,
    network: &watch::Receiver<NetworkStats>,
) -> bool {
    network
        .borrow()
        .estimated_uplink_bps
        .is_none_or(|rate| rate >= 320_000.)
        && catalog.borrow().publications.iter().any(|p| {
            p.local && p.kind == SourceKind::Screen.wire() as i32 && p.viewers > 0 && p.has_audio
        })
}

async fn stream_audio(
    selection: &Selection,
    request: &mut watch::Receiver<Request>,
    catalog: &mut watch::Receiver<VideoCatalog>,
    network: &mut watch::Receiver<NetworkStats>,
    publisher: &VideoPublisher,
) -> anyhow::Result<()> {
    struct Stop(Arc<AtomicBool>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, Relaxed);
        }
    }
    let stop = Stop(Arc::new(AtomicBool::new(false)));
    let stopping = stop.0.clone();
    let (output, mut frames) = mpsc::channel(3);
    let source = selection.source.clone();
    let mode = selection.audio;
    let mut worker =
        tokio::task::spawn_blocking(move || platform::run_audio(source, mode, output, stopping));
    let mut sent: Option<u64> = None;
    loop {
        let allowed = request.borrow_and_update().capture[SourceKind::Screen.index()]
            .as_ref()
            .is_some_and(|s| {
                s.live && s.revision == selection.revision && s.audio == selection.audio
            });
        if !allowed || !audio_allowed(catalog, network) {
            return Ok(());
        }
        tokio::select! {
            result = &mut worker => return result?,
            result = request.changed() => if result.is_err() { return Ok(()); },
            result = catalog.changed() => if result.is_err() { return Ok(()); },
            result = network.changed() => if result.is_err() { return Ok(()); },
            Some(frame) = frames.recv() => {
                if frame.at.elapsed() < Duration::from_millis(80) {
                    let missed = sent.map_or(0, |last| frame.sequence.saturating_sub(last + 1).min(50) as u16);
                    let result = tokio::time::timeout(Duration::from_millis(20), publisher.publish_audio(frame.data, frame.at, missed)).await;
                    if matches!(result, Ok(Ok(()))) { sent = Some(frame.sequence); }
                }
            }
        }
    }
}

async fn source_worker(
    kind: SourceKind,
    mut requests: watch::Receiver<Request>,
    catalog: watch::Receiver<VideoCatalog>,
    network: watch::Receiver<NetworkStats>,
    publisher: VideoPublisher,
    ready: watch::Sender<Option<u64>>,
    events: mpsc::Sender<CallEvent>,
) {
    let mut attempted = None;
    loop {
        let selection = requests.borrow_and_update().capture[kind.index()].clone();
        if let Some(selection) = selection.filter(|s| Some(s.revision) != attempted) {
            attempted = Some(selection.revision);
            let result = capture(
                kind,
                &selection,
                &mut requests,
                CaptureEnvironment {
                    catalog: &catalog,
                    network: &network,
                    publisher: &publisher,
                    ready: &ready,
                    events: &events,
                },
            )
            .await;
            ready.send_replace(None);
            if let Err(error) = result {
                let _ = events
                    .send(CallEvent::Video(Event::Failed(
                        kind,
                        selection.revision,
                        error.to_string(),
                    )))
                    .await;
            }
            continue;
        }
        if requests.changed().await.is_err() {
            return;
        }
    }
}

struct CaptureEnvironment<'a> {
    catalog: &'a watch::Receiver<VideoCatalog>,
    network: &'a watch::Receiver<NetworkStats>,
    publisher: &'a VideoPublisher,
    ready: &'a watch::Sender<Option<u64>>,
    events: &'a mpsc::Sender<CallEvent>,
}

async fn capture(
    kind: SourceKind,
    selection: &Selection,
    requests: &mut watch::Receiver<Request>,
    env: CaptureEnvironment<'_>,
) -> anyhow::Result<()> {
    let mut capture = None::<Capture>;
    let _encoder_device = tokio::task::spawn_blocking(|| codec::prepare_hardware(true));
    let mut catalog_changes = env.catalog.clone();
    let mut network_changes = env.network.clone();
    let mut still_frame = None::<Arc<RgbaFrame>>;
    let mut encoder: Option<PreferredEncoder> = None;
    let mut tick = tokio::time::interval(Duration::from_millis(160));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut source_ready = false;
    let mut pressure_until = Instant::now();
    let mut slow_frames = 0u8;
    let mut budget = None;
    let mut upgraded = Instant::now();
    let mut last_sent: Option<Instant> = None;
    let mut force_next = true;
    let started = Instant::now();
    let mut last_status = String::new();
    let mut measurement = Instant::now();
    let (mut sent_bytes, mut sent_frames, mut local_drops) = (0usize, 0u32, 0u64);
    let mut encode_time = Duration::ZERO;
    loop {
        let desired = requests.borrow_and_update().clone();
        let Some(current) = desired.capture[kind.index()]
            .as_ref()
            .filter(|s| s.revision == selection.revision)
        else {
            if let Some(device) = &mut capture {
                device.close().await;
            }
            return Ok(());
        };
        if !current.live && !desired.visible {
            if let Some(device) = &mut capture {
                device.close().await;
            }
            return Ok(());
        }
        if !source_ready && started.elapsed() > Duration::from_secs(8) {
            anyhow::bail!(
                "No frames from the selected source. Check permissions and open the source again."
            );
        }
        let (active, count) = {
            let catalog = env.catalog.borrow();
            let mut viewed = catalog
                .publications
                .iter()
                .filter(|p| p.local && p.viewers > 0);
            let active = viewed.clone().any(|p| p.kind == kind.wire() as i32);
            let count = viewed.by_ref().count() as u64;
            (active, count)
        };
        let target = if current.live && active {
            codec::source_allocation(
                kind,
                desired.preset,
                env.network
                    .borrow()
                    .estimated_uplink_bps
                    .map(|bps| bps as u64),
                count,
                Instant::now() < pressure_until,
            )
        } else {
            None
        };
        if target != budget {
            let lower = target.is_none()
                || budget.is_none()
                || target
                    .zip(budget)
                    .is_some_and(|(target, previous)| target.bps <= previous.bps);
            if lower || upgraded.elapsed() >= Duration::from_secs(4) {
                budget = target;
                upgraded = Instant::now();
                encoder = None;
                force_next = true;
                slow_frames = 0;
            }
        }
        let quality = if current.live && source_ready {
            budget
        } else {
            Some(PREVIEW)
        };
        if current.live {
            let status = match (active, budget) {
                (false, _) => "Waiting for viewers".to_owned(),
                (_, None) => "Paused for voice bandwidth".to_owned(),
                (_, Some(quality)) => format!(
                    "{} · up to {}p / {} FPS · {:.1} Mbps",
                    encoder.as_ref().map_or("H.264", PreferredEncoder::backend),
                    quality.height,
                    quality.fps,
                    f64::from(quality.bps) / 1_000_000.0
                ),
            };
            if status != last_status
                && env
                    .events
                    .try_send(CallEvent::Video(Event::Status(
                        kind,
                        selection.revision,
                        status.clone(),
                    )))
                    .is_ok()
            {
                last_status = status;
            }
            let elapsed = measurement.elapsed();
            if elapsed >= Duration::from_secs(1) {
                let dropped = capture
                    .as_ref()
                    .map_or(0, |device| device.dropped.swap(0, Relaxed))
                    + local_drops;
                if desired.visible {
                    let fps = f64::from(sent_frames) / elapsed.as_secs_f64();
                    let bitrate = sent_bytes as f64 * 8. / elapsed.as_secs_f64() / 1_000_000.;
                    let encode_ms =
                        encode_time.as_secs_f64() * 1000. / f64::from(sent_frames.max(1));
                    let details = format!(
                        "{fps:.1} FPS sent · {bitrate:.2} Mbps · {encode_ms:.1} ms encode · {dropped} dropped"
                    );
                    let _ = env.events.try_send(CallEvent::Video(Event::Metrics(
                        kind,
                        selection.revision,
                        details,
                    )));
                }
                measurement = Instant::now();
                (sent_bytes, sent_frames, local_drops) = (0, 0, 0);
                encode_time = Duration::ZERO;
            }
        }
        let Some(quality) = quality else {
            if let Some(mut device) = capture.take() {
                device.close().await;
            }
            still_frame = None;
            tokio::select! {
                result = requests.changed() => if result.is_err() { return Ok(()); },
                result = catalog_changes.changed() => if result.is_err() { return Ok(()); },
                result = network_changes.changed() => if result.is_err() { return Ok(()); },
                _ = tick.tick() => {},
            }
            continue;
        };
        let device =
            capture.get_or_insert_with(|| Capture::start(selection.source.clone(), quality));
        device.quality.send_if_modified(|value| {
            if *value == Some(quality) {
                return false;
            }
            *value = Some(quality);
            true
        });
        let captured = tokio::select! {
            biased;
            result = requests.changed() => {
                if result.is_err() { return Ok(()); }
                continue;
            }
            result = &mut device.worker => return result?,
            Some(frame) = device.frames.recv() => Some(frame),
            _ = tick.tick() => None,
        };
        if !current.live {
            if let Some(frame) = captured {
                let handle =
                    Handle::from_rgba(frame.frame.width, frame.frame.height, frame.frame.pixels);
                let event = CallEvent::Video(Event::Preview(kind, selection.revision, handle));
                if env.events.try_send(event).is_ok() {
                    source_ready = true;
                    env.ready.send_replace(Some(selection.revision));
                }
            }
            continue;
        }
        if !source_ready {
            // A camera resumed by shortcut already has consent, but must produce a fresh frame before publication.
            if captured.is_some() {
                source_ready = true;
                env.ready.send_replace(Some(selection.revision));
            }
            continue;
        }
        let (frame, at) = if let Some(captured) = captured {
            let frame = Arc::new(captured.frame);
            if kind == SourceKind::Screen {
                still_frame = Some(frame.clone());
            }
            (frame, captured.at)
        } else if last_sent.is_none_or(|at| at.elapsed() >= Duration::from_secs(2))
            && let Some(frame) = still_frame.clone()
        {
            // WGC skips unchanged content. Keep a recovery point available for late viewers.
            force_next = true;
            (frame, Instant::now())
        } else {
            continue;
        };
        let start = Instant::now();
        let previous = encoder.take();
        let initialized = previous.is_some();
        let keyframe = env.publisher.take_keyframe_request(kind) || force_next;
        let (next, encoded) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let mut encoder = previous.unwrap_or_else(|| PreferredEncoder::new(quality, kind));
            let encoded = encoder.encode(&frame, keyframe)?;
            Ok((encoder, encoded))
        })
        .await??;
        let encoding_elapsed = start.elapsed();
        if initialized && !keyframe && encoding_elapsed > quality.interval() {
            slow_frames = slow_frames.saturating_add(1);
            if slow_frames >= 3 {
                pressure_until = Instant::now() + Duration::from_secs(5);
                slow_frames = 0;
            }
        } else {
            slow_frames = slow_frames.saturating_sub(1);
        }
        encoder = Some(next);
        let allowed = requests.borrow().capture[kind.index()]
            .as_ref()
            .is_some_and(|s| s.live && s.revision == selection.revision);
        let bytes = encoded.len();
        if allowed && bytes != 0 && at.elapsed() < Duration::from_millis(170) {
            let duration = last_sent
                .map_or(quality.interval(), |last| {
                    at.saturating_duration_since(last)
                })
                .clamp(Duration::from_millis(1), Duration::from_secs(3));
            let sent = tokio::time::timeout(
                Duration::from_millis(60),
                env.publisher.publish(kind, encoded, at, duration),
            )
            .await;
            if matches!(sent, Ok(Ok(()))) {
                last_sent = Some(at);
                force_next = false;
                sent_frames += 1;
                sent_bytes += bytes;
                encode_time += encoding_elapsed;
                continue;
            }
        }
        force_next |= bytes != 0;
        local_drops += 1;
    }
}

async fn decode(
    mut track: IncomingVideo,
    sync: AvSync,
    audio: watch::Receiver<AudioState>,
    mut requests: watch::Receiver<Request>,
    events: mpsc::Sender<CallEvent>,
) {
    let mut decoder = PreferredDecoder::default();
    let mut cadence = Cadence::default();
    // Decode while earlier frames wait for paired audio. Coalesce overdue
    // images and cap the queue at three RGBA surfaces per subscription.
    let mut pending = VecDeque::<(Instant, RgbaFrame, &'static str)>::with_capacity(3);
    let id = track.id;
    let selected = |request: &Request| request.subscriptions().any(|selected| selected == id);
    let mut waiting_for_keyframe = true;
    loop {
        let deadline = pending.front().map(|item| item.0);
        let frame = tokio::select! {
            biased;
            result = requests.changed() => {
                if result.is_err() { return; }
                if !selected(&requests.borrow()) {
                    waiting_for_keyframe = true;
                    decoder = PreferredDecoder::default();
                    pending.clear();
                    cadence = Cadence::default();
                }
                continue;
            }
            _ = async {
                if let Some(at) = deadline {
                    if at > Instant::now() {
                        tokio::time::sleep_until(at.into()).await;
                    }
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                let now = Instant::now();
                let mut ready = pending.pop_front();
                while pending.front().is_some_and(|item| item.0 <= now) {
                    ready = pending.pop_front();
                }
                if let Some((_, frame, backend)) = ready && selected(&requests.borrow())
                    && let Ok(slot) = events.try_reserve()
                {
                    let handle = Handle::from_rgba(frame.width, frame.height, frame.pixels);
                    slot.send(CallEvent::Video(Event::Frame(id, handle, backend)));
                }
                continue;
            }
            frame = track.next_frame() => {
                let Some(frame) = frame else { return };
                frame
            }
        };
        if !selected(&requests.borrow()) || (waiting_for_keyframe && !frame.keyframe) {
            continue;
        }
        waiting_for_keyframe = false;
        let audio_buffer =
            Duration::from_millis(u64::from(audio.borrow().playout.current_target_ms));
        let present_at = Instant::now() + sync.presentation_delay(track.id, &frame, audio_buffer);
        // Decode every reference. Only skip RGBA conversion when the display
        // deadline is too close to the previous one, or the UI is backed up.
        let fps = if requests.borrow().floating == Some(id) {
            30.
        } else {
            60.
        };
        let present = pending.len() < 3
            && events.capacity() > 1
            && cadence.due(present_at, Duration::from_secs_f64(1.0 / fps));
        let result = tokio::task::spawn_blocking(move || {
            let decoded = decoder.decode(&frame.data, frame.keyframe, present);
            (decoder, decoded)
        })
        .await;
        let Ok((next, frame)) = result else { return };
        decoder = next;
        if let Ok(Some(frame)) = frame {
            pending.push_back((present_at, frame, decoder.backend()));
        }
    }
}

#[cfg(all(windows, test))]
mod tests {
    use super::*;
    use relay_media_server::{MediaNetwork, client::VoiceSession, server::Sfu};

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "requires permission to open the camera and the exact RELAY_VIDEO_TEST_WINDOW"]
    async fn simultaneous_native_camera_window_and_voice() {
        use crate::video::SourceGroup;
        use relay_media_server::audio::{FRAME_SAMPLES, Mixer, VoiceEncoder};
        let title = std::env::var("RELAY_VIDEO_TEST_WINDOW").unwrap();
        assert!(!title.is_empty());
        let sources = platform::sources().unwrap();
        let camera_name = std::env::var("RELAY_VIDEO_TEST_CAMERA")
            .ok()
            .map(|name| format!("Camera · {name}"));
        let camera = sources
            .iter()
            .find(|s| {
                s.group() == SourceGroup::Camera
                    && camera_name.as_ref().is_none_or(|name| &s.name == name)
            })
            .expect("camera");
        let window = sources
            .iter()
            .find(|s| s.name == title && s.group() == SourceGroup::Window)
            .expect("test window");
        let token = "relay-simultaneous-capture-test";
        let network = MediaNetwork::default();
        assert!(network.bind_ip.is_loopback() && network.ice_servers.is_empty());
        let sfu = Sfu::new(token, network.clone()).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/voice/native", listener.local_addr().unwrap());
        let server = tokio::spawn(axum::serve(listener, sfu.router()).into_future());
        let (mut sender, _incoming) = VoiceSession::connect_with_video(&url, token, &network)
            .await
            .unwrap();
        let (mut viewer, mut packets) = VoiceSession::connect_with_video(&url, token, &network)
            .await
            .unwrap();
        sender.wait_connected().await.unwrap();
        viewer.wait_connected().await.unwrap();
        let full_hd = std::env::var("RELAY_VIDEO_PROBE_MODE").as_deref() == Ok("1080p60");
        let mut state = Request {
            visible: true,
            preset: if full_hd {
                codec::ProfilePreset::FullHdMotion
            } else {
                codec::ProfilePreset::Motion
            },
            ..Request::default()
        };
        for source in [camera, window] {
            state.capture[source.kind().index()] = Some(Selection {
                source: source.clone(),
                revision: 1,
                live: false,
                audio: AudioMode::Off,
            });
        }
        let (control, requests) = watch::channel(state);
        let (view, watching) = watch::channel(Request {
            visible: true,
            ..Request::default()
        });
        let (network_tx, stats) = watch::channel(sender.stats().await);
        let (_audio_tx, audio) = watch::channel(AudioState::default());
        let (events, mut ui) = mpsc::channel(16);
        let (stop, stopping) = watch::channel(false);
        let tx = tokio::spawn(run(
            sender.take_video().unwrap(),
            requests,
            stats.clone(),
            audio.clone(),
            events.clone(),
            stopping.clone(),
        ));
        let rx = tokio::spawn(run(
            viewer.take_video().unwrap(),
            watching,
            stats,
            audio,
            events,
            stopping,
        ));
        let mut ready = [false; 2];
        let mut tracks = HashMap::new();
        let mut frames = [0; 2];
        let mut previous = [None; 2];
        let mut intervals = [Vec::new(), Vec::new()];
        let mut resolutions = [HashMap::new(), HashMap::new()];
        let mut received = [false; 2];
        let mut clock = tokio::time::interval(Duration::from_millis(20));
        clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut mixer = Mixer::default();
        let voice = VoiceEncoder::new()
            .unwrap()
            .encode(&[0.1; FRAME_SAMPLES])
            .unwrap();
        let started = Instant::now();
        let mut first_audio = None;
        let mut sample_start = None;
        let mut sent_voice = 0;
        let sample_duration = Duration::from_secs(if full_hd { 30 } else { 15 });
        while started.elapsed() < sample_duration + Duration::from_secs(16) {
            tokio::select! {
                _ = clock.tick() => {
                    sender.publish(voice.clone()).await.unwrap();
                    sent_voice += 1;
                    if sent_voice % 12 == 0 {
                        network_tx.send_modify(|stats| stats.estimated_uplink_bps = sender.estimated_uplink_bps());
                    }
                    while let Ok(packet) = packets.try_recv() { mixer.push(packet).unwrap(); }
                    if mixer.mix(Instant::now()).iter().any(|sample| sample.abs() > 0.005) {
                        first_audio.get_or_insert_with(|| started.elapsed());
                    }
                }
                Some(CallEvent::Video(event)) = ui.recv() => match event {
                    Event::Preview(kind, _, _) => {
                        ready[kind.index()] = true;
                        if ready == [true; 2] {
                            control.send_modify(|request| {
                                for track in request.capture.iter_mut().flatten() {track.live = true;}
                            });
                        }
                    }
                    Event::Catalog(catalog) => {
                        for p in catalog.publications.iter().filter(|p| !p.local) {
                            let kind = SourceKind::ALL.into_iter().find(|k| k.wire() as i32 == p.kind).unwrap();
                            if tracks.insert(p.id, kind).is_none() {
                                view.send_modify(|request| request.watching.push(p.id));
                            }
                        }
                    }
                    Event::Frame(id, handle, backend) => {
                        let index = tracks[&id].index();
                        let Handle::Rgba {width, height, ..} = handle else {panic!("missing decoded pixels")};
                        if !received[index] {
                            println!("first {:?} UI frame {width}x{height} via {backend} after {:?}", tracks[&id], started.elapsed());
                            received[index] = true;
                        }
                        if received == [true; 2] {
                            sample_start.get_or_insert_with(Instant::now);
                            frames[index] += 1;
                            *resolutions[index].entry((width, height)).or_insert(0usize) += 1;
                            let now = Instant::now();
                            if let Some(last) = previous[index].replace(now) {
                                intervals[index].push(now - last);
                            }
                        }
                    }
                    Event::Failed(kind, _, error) => panic!("{kind:?}: {error}"),
                    Event::Metrics(kind, _, metrics) | Event::Status(kind, _, metrics) => println!("{kind:?} {metrics}"),
                    _ => {}
                }
            }
            if sample_start.is_some_and(|start| start.elapsed() >= sample_duration) {
                break;
            }
        }
        let elapsed = sample_start
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or_default();
        stop.send_replace(true);
        tx.await.unwrap();
        rx.await.unwrap();
        sender.close().await;
        viewer.close().await;
        server.abort();
        println!(
            "first mixed audio {first_audio:?}, {sent_voice} sent, {:?}, {:?}",
            mixer.stats(),
            sfu.stats()
        );
        assert!(
            first_audio.is_some()
                && elapsed >= sample_duration.as_secs_f64()
                && frames.iter().all(|n| *n > 0)
        );
        for kind in SourceKind::ALL {
            let i = kind.index();
            let gaps = &mut intervals[i];
            assert!(!gaps.is_empty());
            gaps.sort_unstable();
            println!(
                "{kind:?} decoded frames {:?}, median interval {:?}, p95 {:?}, max {:?}",
                resolutions[i],
                gaps[gaps.len() / 2],
                gaps[gaps.len() * 95 / 100],
                gaps.last().unwrap()
            );
        }
        assert!(
            mixer.stats().packets * 100 >= sent_voice * 98,
            "voice starved during video"
        );
        println!(
            "UI events per second: camera {:.1}, screen {:.1}",
            frames[0] as f64 / elapsed,
            frames[1] as f64 / elapsed
        );
        if full_hd {
            for sizes in resolutions {
                assert!(
                    sizes.keys().all(|&size| size == (1920, 1080)),
                    "resolution dropped: {sizes:?}"
                );
            }
            assert!(frames[0] as f64 / elapsed >= 29.0 && frames[1] as f64 / elapsed >= 58.0);
            assert_eq!(mixer.stats().missing_frames, 0);
            assert_eq!(sfu.stats().ingress_drops + sfu.stats().egress_drops, 0);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "captures an explicitly selected test display in an isolated local call"]
    async fn native_preview_publish_subscribe_and_stop() {
        const LIMIT: Duration = Duration::from_secs(8);
        const TOKEN: &str = "relay-desktop-preview-test-credential";
        let network = MediaNetwork::default();
        let sfu = Sfu::new(TOKEN, network.clone()).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/voice/desktop", listener.local_addr().unwrap());
        let server = tokio::spawn(axum::serve(listener, sfu.router()).into_future());
        let (mut sender, _sender_audio) = VoiceSession::connect_with_video(&url, TOKEN, &network)
            .await
            .unwrap();
        let (mut viewer, _viewer_audio) = VoiceSession::connect_with_video(&url, TOKEN, &network)
            .await
            .unwrap();
        sender.wait_connected().await.unwrap();
        viewer.wait_connected().await.unwrap();
        let mut remote = viewer.take_video().unwrap();
        let mut state = Request {
            visible: true,
            ..Default::default()
        };
        let test_window = std::env::var("RELAY_VIDEO_TEST_WINDOW").ok();
        let source = platform::sources()
            .unwrap()
            .into_iter()
            .find(|source| {
                if let Some(title) = &test_window {
                    source.name.contains(title)
                } else {
                    source.name.starts_with("Display")
                }
            })
            .expect("capture source");
        state.capture[SourceKind::Screen.index()] = Some(Selection {
            source: source.clone(),
            revision: 1,
            live: false,
            audio: AudioMode::Off,
        });
        let (control, requests) = watch::channel(state);
        let (quality, network) = watch::channel(NetworkStats::default());
        let (_audio, audio) = watch::channel(AudioState::default());
        let (events, mut ui) = mpsc::channel(16);
        let (stop, stopping) = watch::channel(false);
        let worker = tokio::spawn(run(
            sender.take_video().unwrap(),
            requests,
            network,
            audio,
            events,
            stopping,
        ));
        tokio::time::timeout(LIMIT, async {
            while let Some(event) = ui.recv().await {
                match event {
                    CallEvent::Video(Event::Preview(SourceKind::Screen, 1, _)) => return,
                    CallEvent::Video(Event::Failed(_, _, error)) => panic!("{error}"),
                    _ => {}
                }
            }
            panic!("missing local preview");
        })
        .await
        .unwrap();
        assert!(remote.catalog.borrow().publications.is_empty());
        control.send_modify(|request| request.capture[1].as_mut().unwrap().live = true);
        let id = tokio::time::timeout(
            LIMIT,
            remote
                .catalog
                .wait_for(|catalog| catalog.publications.len() == 1),
        )
        .await
        .unwrap()
        .unwrap()
        .publications[0]
            .id;
        remote.set_intent(false, false, vec![id]);
        let mut track = tokio::time::timeout(LIMIT, async {
            loop {
                tokio::select! {
                    track = remote.incoming.recv() => return track.unwrap(),
                    event = ui.recv() => match event {
                        Some(CallEvent::Video(Event::Failed(_, _, error))) => panic!("{error}"),
                        Some(CallEvent::Video(Event::Status(_, _, status) | Event::Metrics(_, _, status))) => println!("{status}"),
                        _ => {}
                    }
                }
            }
        })
        .await
        .expect("native publisher delivered no video packets");
        assert_eq!(track.id, id);
        let start = Instant::now();
        let mut decoder = PreferredDecoder::default();
        let frame = tokio::time::timeout(LIMIT, async {
            loop {
                let encoded = track.next_frame().await.unwrap();
                if let Some(frame) = decoder
                    .decode(&encoded.data, encoded.keyframe, true)
                    .unwrap()
                {
                    return frame;
                }
            }
        })
        .await
        .unwrap();
        println!(
            "Native capture decoded {}×{} over the SFU in {:?} after track arrival",
            frame.width,
            frame.height,
            start.elapsed()
        );
        quality.send_modify(|stats| stats.estimated_uplink_bps = Some(300_000.));
        tokio::time::timeout(LIMIT, async {
            loop {
                if matches!(ui.recv().await.unwrap(), CallEvent::Video(Event::Status(SourceKind::Screen, 1, status)) if status.contains("Paused")) {
                    break;
                }
            }
        }).await.expect("video should yield bandwidth to voice");
        control.send_modify(|request| request.capture[1] = None);
        tokio::time::timeout(
            LIMIT,
            remote
                .catalog
                .wait_for(|catalog| catalog.publications.is_empty()),
        )
        .await
        .unwrap()
        .unwrap();

        // An already authorized source can be restarted with the room hidden.
        control.send_modify(|request| {
            request.visible = false;
            request.capture[SourceKind::Screen.index()] = Some(Selection {
                source,
                revision: 2,
                live: true,
                audio: AudioMode::Off,
            });
        });
        tokio::time::timeout(
            LIMIT,
            remote
                .catalog
                .wait_for(|catalog| catalog.publications.len() == 1),
        )
        .await
        .expect("the resumed source should publish after probing a frame")
        .unwrap();
        stop.send_replace(true);
        worker.await.unwrap();
        sender.close().await;
        viewer.close().await;
        server.abort();
    }
}
