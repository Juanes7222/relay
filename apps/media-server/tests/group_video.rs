use std::{
    net::Ipv4Addr,
    time::{Duration, Instant},
};

use relay_media_server::{
    MediaNetwork,
    audio::{FRAME_SAMPLES, VoiceEncoder},
    client::{VoicePacket, VoiceSession},
    server::Sfu,
    video::{
        IncomingVideo, SourceKind, VideoPublisher, VideoSession,
        codec::{
            self, PreferredDecoder, PreferredEncoder, ProfilePreset, RgbaFrame, SoftwareDecoder,
            SoftwareEncoder,
        },
    },
};
use tokio::{net::TcpListener, sync::mpsc};

const TOKEN: &str = "relay-video-test-room-access-key";
const DEADLINE: Duration = Duration::from_secs(6);

async fn connect(url: &str) -> (VoiceSession, VideoSession, mpsc::Receiver<VoicePacket>) {
    let (mut voice, packets) =
        VoiceSession::connect_with_video(url, TOKEN, &MediaNetwork::default())
            .await
            .expect("connect video signaling");
    voice.wait_connected().await.expect("connect WebRTC");
    let video = voice.take_video().expect("server supports video");
    (voice, video, packets)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "opt-in comparative three-client media workload"]
async fn compare_voice_and_video_workloads() {
    let with_video = std::env::var("RELAY_VIDEO_PROBE").as_deref() == Ok("video");
    let preset = match std::env::var("RELAY_VIDEO_PROBE_MODE").as_deref() {
        Ok("1080p60") => ProfilePreset::FullHdMotion,
        Ok("720p60") => ProfilePreset::Motion,
        _ => ProfilePreset::Games,
    };
    let quality = preset.quality();
    let epoch = Instant::now();
    let sfu = Sfu::new(TOKEN, MediaNetwork::default()).unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(axum::serve(listener, sfu.router()).into_future());
    let url = format!("ws://{address}/voice/load");
    let (publisher, mut video, mut incoming) = connect(&url).await;
    let (first, mut first_video, mut first_audio) = connect(&url).await;
    let (second, mut second_video, mut second_audio) = connect(&url).await;
    let mut decode = tokio::task::JoinSet::new();
    let warmup = with_video.then(|| tokio::task::spawn_blocking(|| codec::prepare_hardware(true)));
    if with_video {
        video.set_intent(false, true, Vec::new());
        for viewer in [&mut first_video, &mut second_video] {
            let publication = tokio::time::timeout(
                DEADLINE,
                viewer
                    .catalog
                    .wait_for(|catalog| catalog.publications.len() == 1),
            )
            .await
            .unwrap()
            .unwrap()
            .publications[0]
                .id;
            viewer.set_intent(false, false, vec![publication]);
        }
        tokio::time::timeout(
            DEADLINE,
            video.catalog.wait_for(|catalog| {
                catalog
                    .publications
                    .iter()
                    .any(|p| p.local && p.viewers == 2)
            }),
        )
        .await
        .unwrap()
        .unwrap();
        for mut viewer in [first_video, second_video] {
            decode.spawn_blocking(move || {
                let client = tokio::runtime::Handle::current();
                let mut track = client.block_on(viewer.incoming.recv()).unwrap();
                let mut decoder = PreferredDecoder::default();
                let mut count = 0;
                let mut delays = Vec::new();
                let mut decode_time = Duration::ZERO;
                while let Some(frame) = client.block_on(track.next_frame()) {
                    let start = Instant::now();
                    if let Some(decoded) =
                        decoder.decode(&frame.data, frame.keyframe, true).unwrap()
                    {
                        count += 1;
                        decode_time += start.elapsed();
                        assert_eq!(
                            (decoded.width as usize, decoded.height as usize),
                            (quality.width, quality.height)
                        );
                        if quality.fps == 60 {
                            let mut ms = 0u64;
                            for bit in 0..16 {
                                let center = (8 * quality.width + bit * 16 + 8) * 4;
                                ms |= u64::from(decoded.pixels[center] > 128) << bit;
                            }
                            delays.push(epoch.elapsed().as_millis().saturating_sub(ms as u128));
                        }
                    }
                }
                (count, decode_time, decoder.backend(), delays)
            });
        }
    }
    let _device = if let Some(task) = warmup {
        let device = task.await.unwrap();
        println!(
            "Setup including transport and codec warmup {:?}",
            epoch.elapsed()
        );
        Some(device)
    } else {
        None
    };
    let elapsed = Duration::from_secs(6);
    let started = Instant::now();
    let encoded_video = video.publisher.clone();
    let producer = with_video.then(|| {
        tokio::task::spawn_blocking(move || {
            let client = tokio::runtime::Handle::current();
            let mut quality = quality;
            if quality.fps == 30 {
                quality.bps = 800_000;
            }
            let mut encoder = PreferredEncoder::new(quality, SourceKind::Screen);
            let mut frame = RgbaFrame {
                width: quality.width as u32,
                height: quality.height as u32,
                pixels: [60, 100, 160, 255].repeat(quality.width * quality.height),
            };
            let mut tick = client.block_on(async { tokio::time::interval(quality.interval()) });
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut count = 0u32;
            let mut size = 0usize;
            let mut encode_time = Duration::ZERO;
            while started.elapsed() < elapsed {
                client.block_on(tick.tick());
                if started.elapsed() >= elapsed {
                    break;
                }
                let row = (count as usize * 11) % (quality.height - 10);
                let stride = quality.width * 4;
                for pixel in frame.pixels[row * stride..(row + 10) * stride].chunks_exact_mut(4) {
                    pixel[0] = (count % 255) as u8;
                }
                let at = Instant::now();
                // Encode the monotonic timestamp as high-contrast blocks so
                // packet loss and frame skipping cannot shift the sample pairs.
                if quality.fps == 60 {
                    let ms = at.duration_since(epoch).as_millis();
                    for row in frame.pixels.chunks_exact_mut(stride).take(16) {
                        for (bit, block) in row.chunks_exact_mut(64).take(16).enumerate() {
                            block.fill(if ms & (1 << bit) == 0 { 16 } else { 240 });
                        }
                    }
                }
                let bytes = encoder
                    .encode(
                        &frame,
                        encoded_video.take_keyframe_request(SourceKind::Screen),
                    )
                    .unwrap();
                encode_time += at.elapsed();
                if !bytes.is_empty() {
                    size += bytes.len();
                    count += 1;
                    client
                        .block_on(encoded_video.publish(
                            SourceKind::Screen,
                            bytes,
                            at,
                            quality.interval(),
                        ))
                        .unwrap();
                }
            }
            (count, size, encode_time, encoder.backend())
        })
    });
    let voice = VoiceEncoder::new()
        .unwrap()
        .encode(&[0.10; FRAME_SAMPLES])
        .unwrap();
    let mut clock = tokio::time::interval(Duration::from_millis(20));
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut received_audio = 0;
    while started.elapsed() < elapsed {
        clock.tick().await;
        for peer in [&publisher, &first, &second] {
            peer.publish(voice.clone()).await.unwrap();
        }
        for audio in [&mut incoming, &mut first_audio, &mut second_audio] {
            while audio.try_recv().is_ok() {
                received_audio += 1;
            }
        }
    }
    if let Some(producer) = producer {
        let (frames, bytes, encoding, backend) = producer.await.unwrap();
        println!(
            "{backend} encoded {frames} frames and {bytes} bytes, average encode {:.2} ms",
            encoding.as_secs_f64() * 1000. / f64::from(frames.max(1))
        );
        assert!(frames > 70);
    }
    assert!(received_audio > 900, "voice packets {received_audio}");
    println!(
        "received {received_audio} voice packets in {:?}; {:?}",
        started.elapsed(),
        sfu.stats()
    );
    for peer in [first, second, publisher] {
        peer.close().await;
    }
    while let Some(result) = decode.join_next().await {
        let (frames, elapsed, backend, mut delays) = result.unwrap();
        println!(
            "{backend} decoded {frames} frames, average decode {:.2} ms",
            elapsed.as_secs_f64() * 1000. / f64::from(frames.max(1))
        );
        assert!(frames > 50);
        if quality.fps == 60 {
            delays.sort_unstable();
            println!(
                "{}p, {:.1} decoded FPS, source to decoded p50={} ms p95={} ms max={} ms",
                quality.height,
                f64::from(frames) / 6.,
                delays[delays.len() / 2],
                delays[delays.len() * 95 / 100],
                delays.last().unwrap()
            );
        }
    }
    server.abort();
}

async fn video_source(sender: VideoPublisher, kind: SourceKind, color: [u8; 4]) {
    let mut quality = ProfilePreset::Economy.quality();
    quality.bps = 300_000;
    let interval = quality.interval();
    let mut encoder = SoftwareEncoder::new(quality, kind).unwrap();
    let mut rgba = color.repeat(320 * 180);
    let mut tick = tokio::time::interval(interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut frame = 0_u8;
    loop {
        tick.tick().await;
        let at = Instant::now();
        frame = frame.wrapping_add(4);
        for pixel in rgba.chunks_exact_mut(4).skip(8 * 320).take(8 * 320) {
            pixel[0] = frame;
        }
        let data = encoder.encode_rgba(&rgba, 320, 180, false).unwrap();
        if !data.is_empty() {
            sender.publish(kind, data, at, interval).await.unwrap();
        }
    }
}

async fn verify_track(mut track: IncomingVideo) -> (u64, bool, Duration) {
    let start = Instant::now();
    let id = track.id;
    let mut decoder = SoftwareDecoder::new().unwrap();
    loop {
        let unit = track.next_frame().await.expect("video access unit");
        if let Some(decoded) = decoder.decode(&unit.data).unwrap() {
            assert_eq!((decoded.width, decoded.height), (320, 180));
            let middle = (90 * 320 + 160) * 4;
            return (
                id,
                decoded.pixels[middle] > decoded.pixels[middle + 2],
                start.elapsed(),
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_h264_and_voice_with_selective_subscription_and_room_isolation() {
    let sfu = Sfu::new(TOKEN, MediaNetwork::default()).unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(axum::serve(listener, sfu.router()).into_future());
    let url = format!("ws://{address}/voice/shared");
    assert!(
        VoiceSession::connect_with_video(&url, "invalid-token", &MediaNetwork::default())
            .await
            .is_err()
    );
    let (alice, mut screen, _) = connect(&url).await;
    let (bob, mut camera, _) = connect(&url).await;
    let (carol, mut viewer, mut voice) = connect(&url).await;
    let isolated = format!("ws://{address}/voice/other");
    let (outside, mut stranger, _) = connect(&isolated).await;
    let (legacy, _) = VoiceSession::connect(&url, TOKEN, &MediaNetwork::default())
        .await
        .unwrap();
    screen.set_intent_with_audio(false, true, true, vec![]);
    camera.set_intent(true, true, vec![]);

    let catalog = tokio::time::timeout(
        DEADLINE,
        viewer.catalog.wait_for(|c| c.publications.len() == 3),
    )
    .await
    .unwrap()
    .unwrap()
    .clone();
    let display = catalog
        .publications
        .iter()
        .find(|p| p.kind == SourceKind::Screen.wire() as i32 && p.has_audio)
        .unwrap()
        .id;
    let other_display = catalog
        .publications
        .iter()
        .find(|p| p.kind == SourceKind::Screen.wire() as i32 && !p.has_audio)
        .unwrap()
        .id;
    let webcam = catalog
        .publications
        .iter()
        .find(|p| p.kind == SourceKind::Camera.wire() as i32)
        .unwrap()
        .id;
    viewer.set_intent(false, false, vec![display, webcam, other_display]);
    stranger.set_intent(false, false, vec![display, webcam, other_display]);
    tokio::time::timeout(
        DEADLINE,
        screen.catalog.wait_for(|c| {
            c.publications
                .iter()
                .any(|p| p.id == display && p.viewers == 1)
        }),
    )
    .await
    .unwrap()
    .unwrap();
    tokio::time::timeout(
        DEADLINE,
        camera.catalog.wait_for(|c| {
            c.publications
                .iter()
                .any(|p| p.id == webcam && p.viewers == 1)
        }),
    )
    .await
    .unwrap()
    .unwrap();
    let red = tokio::spawn(video_source(
        screen.publisher.clone(),
        SourceKind::Screen,
        [230, 30, 30, 255],
    ));
    let blue = tokio::spawn(video_source(
        camera.publisher.clone(),
        SourceKind::Camera,
        [25, 30, 230, 255],
    ));
    let second_display = tokio::spawn(video_source(
        camera.publisher.clone(),
        SourceKind::Screen,
        [25, 30, 230, 255],
    ));
    let (first, second, third) = tokio::time::timeout(DEADLINE, async {
        let opus = VoiceEncoder::new()
            .unwrap()
            .encode(&[0.15; FRAME_SAMPLES])
            .unwrap();
        let shared_opus = VoiceEncoder::shared_audio()
            .unwrap()
            .encode(&[0.1; FRAME_SAMPLES])
            .unwrap();
        let first = viewer.incoming.recv().await.unwrap();
        let second = viewer.incoming.recv().await.unwrap();
        let third = viewer.incoming.recv().await.unwrap();
        alice.publish(opus.clone()).await.unwrap();
        bob.publish(opus).await.unwrap();
        screen
            .publisher
            .publish_audio(shared_opus, Instant::now(), 0)
            .await
            .unwrap();
        let mut sources = std::collections::HashSet::new();
        for _ in 0..3 {
            sources.insert(voice.recv().await.unwrap().participant);
        }
        assert_eq!(sources.len(), 3);
        assert!(sources.contains(format!("share-{display}").as_str()));
        tokio::join!(
            verify_track(first),
            verify_track(second),
            verify_track(third)
        )
    })
    .await
    .unwrap();
    assert_ne!(first.0, second.0);
    assert_ne!(first.0, third.0);
    assert_ne!(second.0, third.0);
    for (id, red, decode_time) in [first, second, third] {
        assert_eq!(red, id == display);
        eprintln!("First decoded frame after attaching to track {id}: {decode_time:?}");
    }
    assert!(stranger.catalog.borrow().publications.is_empty());
    assert!(stranger.incoming.try_recv().is_err());
    viewer.set_intent(false, false, vec![webcam]);
    tokio::time::timeout(
        DEADLINE,
        screen.catalog.wait_for(|c| {
            c.publications
                .iter()
                .any(|p| p.id == display && p.viewers == 0)
        }),
    )
    .await
    .unwrap()
    .unwrap();
    red.abort();
    screen.set_intent(false, false, vec![]);
    tokio::time::timeout(
        DEADLINE,
        viewer.catalog.wait_for(|c| {
            c.publications.len() == 2 && !c.publications.iter().any(|p| p.id == display)
        }),
    )
    .await
    .unwrap()
    .unwrap();
    blue.abort();
    second_display.abort();
    for voice in [alice, bob, carol, outside, legacy] {
        voice.close().await;
    }
    server.abort();
}
