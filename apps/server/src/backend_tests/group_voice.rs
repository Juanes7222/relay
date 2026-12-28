use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};

use relay_media_server::{
    MediaNetwork,
    admission::{AdmissionError, GrantProvider, NodeAuthorizer},
    audio::{FRAME_SAMPLES, Mixer, VoiceEncoder},
    client::{VoicePacket, VoiceSession},
    server::Sfu,
};
use serde_json::{Value, json};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{mpsc, watch},
    task::JoinHandle,
    time,
};
use uuid::Uuid;

use super::{Fixture, username, value};

type Peer = (VoiceSession, mpsc::Receiver<VoicePacket>);

async fn serve(router: axum::Router) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (address, server)
}

async fn proxy(
    target: SocketAddr,
) -> (
    SocketAddr,
    watch::Sender<bool>,
    mpsc::Receiver<()>,
    JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (enabled, changes) = watch::channel(true);
    let (accepted, connections) = mpsc::channel(4);
    let task = tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let mut route = changes.clone();
            if !*route.borrow() {
                continue;
            }
            let accepted = accepted.clone();
            tokio::spawn(async move {
                let Ok(mut server) = TcpStream::connect(target).await else {
                    return;
                };
                let _ = client.set_nodelay(true);
                let _ = server.set_nodelay(true);
                let _ = accepted.try_send(());
                tokio::select! {
                    _ = route.wait_for(|enabled| !*enabled) => {}
                    _ = tokio::io::copy_bidirectional(&mut client, &mut server) => {}
                }
            });
        }
    });
    (address, enabled, connections, task)
}

async fn ready(peer: Result<Peer, anyhow::Error>) -> Peer {
    let (mut session, packets) = peer.unwrap();
    session.wait_connected().await.unwrap();
    (session, packets)
}

async fn counts(node: &Sfu, rooms: usize, participants: usize) {
    time::timeout(Duration::from_secs(8), async {
        loop {
            let stats = node.stats();
            if (stats.rooms, stats.participants) == (rooms, participants) {
                break;
            }
            time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("unexpected SFU state: {:?}", node.stats()));
}

async fn audio_flow(
    sender: &VoiceSession,
    receiver: &mut mpsc::Receiver<VoicePacket>,
    identity: &str,
) -> Duration {
    let signal =
        std::array::from_fn::<_, FRAME_SAMPLES, _>(|sample| (sample as f32 * 0.071).sin() * 0.1);
    let encoded = VoiceEncoder::new().unwrap().encode(&signal).unwrap();
    let start = Instant::now();
    time::timeout(Duration::from_secs(3), async {
        let mut mixer = Mixer::default();
        let mut tick = time::interval(Duration::from_millis(20));
        loop {
            tick.tick().await;
            sender.publish(encoded.clone()).await.unwrap();
            while let Ok(packet) = receiver.try_recv() {
                assert_eq!(packet.participant.split_once('/').unwrap().0, identity);
                mixer.push(packet).unwrap();
            }
            if mixer
                .mix(Instant::now())
                .iter()
                .any(|sample| sample.abs() > 0.005)
            {
                break;
            }
        }
    })
    .await
    .unwrap();
    start.elapsed()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires an isolated PostgreSQL database via RELAY_DATABASE_URL"]
async fn account_voice_room_admission_resume_and_revocation() {
    let fixture = Fixture::new().await;
    let invite = fixture.site_invite().await;
    let owner = fixture
        .register(&username(), value(&invite, "token"), 201)
        .await;
    let owner_token = value(&owner, "token");
    let community = fixture
        .api(
            "POST",
            "/communities",
            Some(owner_token),
            json!({"name":"Voice integration"}),
            201,
        )
        .await;
    let community_id: Uuid = value(&community, "id").parse().unwrap();
    let root = format!("/communities/{community_id}");
    let channels = format!("{root}/channels");
    let room = fixture
        .api(
            "POST",
            &channels,
            Some(owner_token),
            json!({"name":"Voice","kind":"voice","minimum_role":"member"}),
            201,
        )
        .await;
    let isolated = fixture
        .api(
            "POST",
            &channels,
            Some(owner_token),
            json!({"name":"Other","kind":"voice","minimum_role":"owner"}),
            201,
        )
        .await;
    let room_id: Uuid = value(&room, "id").parse().unwrap();
    let other_id: Uuid = value(&isolated, "id").parse().unwrap();
    let mut members = Vec::new();
    for _ in 0..2 {
        let invite = fixture
            .api(
                "POST",
                &format!("{root}/invitations"),
                Some(owner_token),
                Value::Null,
                201,
            )
            .await;
        members.push(
            fixture
                .register(&username(), value(&invite, "token"), 201)
                .await,
        );
    }
    let invite = fixture.site_invite().await;
    let outsider = fixture
        .register(&username(), value(&invite, "token"), 201)
        .await;

    let (public, public_task) = serve(fixture.public.clone()).await;
    let (private, private_task) = serve(fixture.internal.clone()).await;
    let provider = |account: &Value, room| {
        GrantProvider::new(
            &format!("http://{public}"),
            value(account, "token").into(),
            community_id,
            room,
        )
        .unwrap()
    };
    let network = MediaNetwork::from_env().unwrap();
    let node = Sfu::authenticated(
        NodeAuthorizer::new(&format!("http://{private}"), fixture.node.clone()).unwrap(),
        network.clone(),
    );
    let (media, media_task) = serve(node.router()).await;
    let url = format!("ws://{media}/voice/{room_id}");
    let other_url = format!("ws://{media}/voice/{other_id}");
    let grant = provider(&owner, room_id).issue().await.unwrap();

    assert!(matches!(
        provider(&outsider, room_id).issue().await,
        Err(AdmissionError::Denied)
    ));
    assert!(matches!(
        provider(&members[0], other_id).issue().await,
        Err(AdmissionError::Denied)
    ));
    assert!(
        VoiceSession::connect(&url, owner_token, &network)
            .await
            .is_err()
    );
    assert!(
        VoiceSession::connect(&other_url, &grant.token, &network)
            .await
            .is_err()
    );
    let owner_peer = ready(VoiceSession::connect(&url, &grant.token, &network).await).await;
    assert!(
        VoiceSession::connect(&url, &grant.token, &network)
            .await
            .is_err(),
        "a claimed grant was reused"
    );

    let (route, available, mut accepted, proxy_task) = proxy(media).await;
    let mut first = ready(
        VoiceSession::connect_account(
            &format!("ws://{route}/voice/{room_id}"),
            &provider(&members[0], room_id),
            &network,
        )
        .await,
    )
    .await;
    assert!(accepted.recv().await.is_some());
    let mut other = ready(
        VoiceSession::connect_account(&other_url, &provider(&owner, other_id), &network).await,
    )
    .await;
    counts(&node, 2, 3).await;
    let owner_id = value(&owner["user"], "id");
    let latency = audio_flow(&owner_peer.0, &mut first.1, owner_id).await;
    assert!(other.1.try_recv().is_err());
    println!("account voice first decoded PCM: {latency:?}");

    available.send_replace(false);
    time::sleep(Duration::from_millis(600)).await;
    let continued = audio_flow(&owner_peer.0, &mut first.1, owner_id).await;
    counts(&node, 2, 3).await;
    let started = Instant::now();
    available.send_replace(true);
    time::timeout(Duration::from_secs(5), accepted.recv())
        .await
        .unwrap()
        .unwrap();
    println!(
        "signaling transport restored after {:?}; audio while disconnected rendered after {continued:?}",
        started.elapsed()
    );

    // A new publisher forces negotiation on the signaling connection that resumed.
    let mut second =
        ready(VoiceSession::connect_account(&url, &provider(&members[1], room_id), &network).await)
            .await;
    counts(&node, 2, 4).await;
    while first.1.try_recv().is_ok() {}
    audio_flow(&second.0, &mut first.1, value(&members[1]["user"], "id")).await;
    audio_flow(&owner_peer.0, &mut second.1, owner_id).await;
    assert_eq!(first.0.stats().await.signaling_resumes, 1);

    let offers = second.0.stats().await.negotiations;
    second.0.request_ice_restart();
    time::timeout(Duration::from_secs(10), async {
        while second.0.stats().await.negotiations <= offers {
            time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SFU did not negotiate the ICE restart");
    second.0.wait_connected().await.unwrap();
    while second.1.try_recv().is_ok() {}
    audio_flow(&owner_peer.0, &mut second.1, owner_id).await;

    let member_id = value(&members[0]["user"], "id");
    let started = Instant::now();
    fixture
        .api(
            "DELETE",
            &format!("{root}/members/{member_id}"),
            Some(owner_token),
            Value::Null,
            204,
        )
        .await;
    counts(&node, 2, 3).await;
    assert!(matches!(
        provider(&members[0], room_id).issue().await,
        Err(AdmissionError::Denied)
    ));
    println!(
        "active media removed after membership revocation: {:?}",
        started.elapsed()
    );
    first.0.close().await;

    fixture
        .api(
            "DELETE",
            "/sessions/current",
            Some(value(&members[1], "token")),
            Value::Null,
            204,
        )
        .await;
    counts(&node, 2, 2).await;
    second.0.close().await;
    owner_peer.0.close().await;
    other.0.close().await;
    counts(&node, 0, 0).await;
    proxy_task.abort();
    media_task.abort();
    public_task.abort();
    private_task.abort();
}
