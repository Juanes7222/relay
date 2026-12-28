use std::{
    collections::HashSet,
    net::Ipv4Addr,
    time::{Duration, Instant},
};

use relay_media_server::{
    MediaNetwork,
    audio::{FRAME_SAMPLES, Mixer, VoiceEncoder},
    client::{FRAME_DURATION, VoicePacket, VoiceSession},
    server::Sfu,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
};

const TOKEN: &str = "relay-test-only-room-access-key";
type Client = (VoiceSession, mpsc::Receiver<VoicePacket>);

async fn connect(base: &str, room: &str) -> Client {
    let (mut peer, receiver) = VoiceSession::connect(
        &format!("{base}/voice/{room}"),
        TOKEN,
        &MediaNetwork::from_env().unwrap(),
    )
    .await
    .expect("join voice room");
    peer.wait_connected().await.expect("connect WebRTC");
    (peer, receiver)
}

async fn switch_membership(sfu: &Sfu, expected: usize) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while sfu.stats().participants != expected {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("participant count should settle");
}

async fn exercise(clients: &mut [&mut Client], impair: bool) {
    exercise_for(clients, impair, 75).await;
}

async fn exercise_for(clients: &mut [&mut Client], impair: bool, frames: usize) {
    let pcm: [f32; FRAME_SAMPLES] =
        std::array::from_fn(|i| (std::f32::consts::TAU * 300.0 * i as f32 / 48_000.0).sin() * 0.15);
    let opus = VoiceEncoder::new().unwrap().encode(&pcm).unwrap();
    let mut sources = vec![HashSet::new(); clients.len()];
    let mut mixers: Vec<_> = clients.iter().map(|_| Mixer::default()).collect();
    let mut audible_at = vec![None; clients.len()];
    let mut tick = tokio::time::interval(FRAME_DURATION);
    let start = Instant::now();
    for frame in 0..frames {
        tick.tick().await;
        for (client, ((sources, mixer), audible)) in clients.iter_mut().zip(
            sources
                .iter_mut()
                .zip(mixers.iter_mut())
                .zip(audible_at.iter_mut()),
        ) {
            match (impair, frame) {
                (true, 25 | 45..=47) => {}
                (true, 26) => client.0.publish_after_gap(opus.clone(), 1).await.unwrap(),
                (true, 48) => client.0.publish_after_gap(opus.clone(), 3).await.unwrap(),
                _ => client
                    .0
                    .publish(opus.clone())
                    .await
                    .expect("publish encoded voice"),
            }
            while let Ok(packet) = client.1.try_recv() {
                sources.insert(packet.participant.clone());
                mixer.push(packet).unwrap();
            }
            let mixed = mixer.mix(Instant::now());
            if mixed.iter().any(|sample| sample.abs() > 0.005) {
                audible.get_or_insert_with(|| start.elapsed());
            }
        }
    }
    for (index, ((sources, audible), mixer)) in
        sources.iter().zip(audible_at).zip(mixers).enumerate()
    {
        assert_eq!(
            sources.len(),
            clients.len() - 1,
            "missing remote streams: {sources:?}"
        );
        let audible = audible.expect("Opus should decode to audible PCM");
        let stats = mixer.stats();
        assert!(stats.packets >= 10, "voice packet flow did not stabilize");
        if impair {
            assert!(stats.missing_frames > 0);
            assert!(stats.fec_attempts > 0);
            assert!(stats.concealed_frames > 0);
        }
        eprintln!(
            "first decoded audio after {audible:?}; playout {stats:?}; transport {:?}",
            clients[index].0.stats().await
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "opt-in simultaneous room load probe"]
async fn concurrent_room_load() {
    let sfu = Sfu::new(TOKEN, MediaNetwork::from_env().unwrap()).unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let base = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(axum::serve(listener, sfu.router()).into_future());
    let participants = std::env::var("RELAY_VOICE_LOAD_PER_ROOM")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(10);
    let seconds = std::env::var("RELAY_VOICE_LOAD_SECONDS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(10);
    assert!((2..=12).contains(&participants) && (2..=3600).contains(&seconds));
    let connect_room = async |room: &str| {
        let mut clients = Vec::new();
        for _ in 0..participants {
            clients.push(connect(&base, room).await);
        }
        clients
    };
    let (mut left, mut right) = tokio::join!(connect_room("left"), connect_room("right"));
    let mut left_peers = left.iter_mut().collect::<Vec<_>>();
    let mut right_peers = right.iter_mut().collect::<Vec<_>>();
    tokio::join!(
        exercise_for(&mut left_peers, false, seconds * 50),
        exercise_for(&mut right_peers, false, seconds * 50),
    );
    for (session, _) in left.into_iter().chain(right) {
        session.close().await;
    }
    switch_membership(&sfu, 0).await;
    println!(
        "concurrent voice load: {participants} per room over {seconds}s; {:?}",
        sfu.stats()
    );
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_way_voice_churn_isolation_and_rejoin() {
    let sfu = Sfu::new(TOKEN, MediaNetwork::from_env().unwrap()).unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let base = format!("ws://{address}");
    let server = tokio::spawn(axum::serve(listener, sfu.router()).into_future());

    let invalid = VoiceSession::connect(
        &format!("{base}/voice/group"),
        "invalid",
        &MediaNetwork::default(),
    )
    .await;
    assert!(invalid.is_err());
    assert_eq!(sfu.stats().participants, 0);

    let mut a = connect(&base, "group").await;
    let mut b = connect(&base, "group").await;
    let proxy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let proxy_base = format!("ws://{}", proxy.local_addr().unwrap());
    let proxy_task = tokio::spawn(async move {
        let (mut downstream, _) = proxy.accept().await.unwrap();
        let mut upstream = TcpStream::connect(address).await.unwrap();
        tokio::io::copy_bidirectional(&mut downstream, &mut upstream).await
    });
    let mut c = connect(&proxy_base, "group").await;
    let mut isolated = connect(&base, "other").await;
    exercise(&mut [&mut a, &mut b, &mut c], false).await;
    assert!(
        isolated.1.try_recv().is_err(),
        "media crossed a room boundary"
    );

    // Cut the WebSocket without a close frame while both other peers remain connected.
    proxy_task.abort();
    let _ = proxy_task.await;
    switch_membership(&sfu, 3).await;
    c.0.close().await;
    while a.1.try_recv().is_ok() {}
    while b.1.try_recv().is_ok() {}
    tokio::time::sleep(Duration::from_millis(100)).await;
    let rejoin_start = Instant::now();
    let mut c = connect(&base, "group").await;
    eprintln!("WebRTC reconnect handshake: {:?}", rejoin_start.elapsed());
    exercise(&mut [&mut a, &mut b, &mut c], true).await;

    for (session, _) in [a, b, c, isolated] {
        session.close().await;
    }
    switch_membership(&sfu, 0).await;
    let stats = sfu.stats();
    assert_eq!(stats.rooms, 0);
    assert!(stats.received_packets > 100 && stats.forwarded_packets > 200);
    eprintln!("SFU {stats:?}");
    server.abort();
}

#[tokio::test]
async fn sfu_shutdown_releases_connected_peers_and_stops_admission() {
    let sfu = Sfu::new(TOKEN, MediaNetwork::default()).unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let base = format!("ws://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(axum::serve(listener, sfu.router()).into_future());
    let (session, _packets) = connect(&base, "shutdown").await;
    assert_eq!(sfu.stats().participants, 1);

    sfu.shutdown();
    tokio::time::timeout(Duration::from_secs(5), sfu.drain())
        .await
        .expect("SFU should release admission permits after peers close");
    assert_eq!(sfu.stats().participants, 0);
    assert_eq!(sfu.stats().rooms, 0);
    assert!(
        VoiceSession::connect(
            &format!("{base}/voice/shutdown"),
            TOKEN,
            &MediaNetwork::default()
        )
        .await
        .is_err()
    );
    session.close().await;
    server.abort();
}
