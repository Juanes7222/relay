use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};

use relay_media_server::{
    MediaNetwork,
    admission::{AdmissionError, GrantProvider, NodeAuthorizer},
    audio::{FRAME_SAMPLES, Mixer, VoiceEncoder},
    client::{DirectCallError, VoicePacket, VoiceSession},
    server::Sfu,
    video::{
        SourceKind, VideoSession,
        codec::{ProfilePreset, SoftwareDecoder, SoftwareEncoder},
    },
};
use relay_protocol::v1::VoiceAudioState;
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

async fn roster(peer: &VoiceSession, identities: &[&str]) {
    let mut expected = identities.to_vec();
    expected.sort_unstable();
    let mut members = peer.roster();
    time::timeout(Duration::from_secs(5), async {
        members
            .wait_for(|current| current == &expected)
            .await
            .unwrap();
    })
    .await
    .expect("unexpected voice roster");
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

async fn video_flow(
    publisher: &VideoSession,
    viewer: &mut VideoSession,
    publisher_id: &str,
    kind: SourceKind,
) -> (u64, JoinHandle<Option<Instant>>) {
    publisher.set_intent(
        kind == SourceKind::Camera,
        kind == SourceKind::Screen,
        Vec::new(),
    );
    let publication_id = time::timeout(
        Duration::from_secs(4),
        viewer.catalog.wait_for(|catalog| {
            catalog
                .publications
                .iter()
                .any(|p| p.user_id == publisher_id && p.kind == kind.wire() as i32)
        }),
    )
    .await
    .unwrap()
    .unwrap()
    .publications[0]
        .id;
    viewer.set_intent(false, false, vec![publication_id]);
    let mut demand = publisher.catalog.clone();
    time::timeout(
        Duration::from_secs(4),
        demand.wait_for(|catalog| {
            catalog
                .publications
                .iter()
                .any(|p| p.local && p.id == publication_id && p.viewers == 1)
        }),
    )
    .await
    .unwrap()
    .unwrap();
    let quality = ProfilePreset::Economy.quality();
    let mut encoder = SoftwareEncoder::new(quality, kind).unwrap();
    let pixels = [30, 100, 190, 255].repeat(320 * 180);
    let uplink = publisher.publisher.clone();
    let frames = tokio::spawn(async move {
        let mut tick = time::interval(quality.interval());
        for _ in 0..24 {
            tick.tick().await;
            let at = Instant::now();
            let frame = encoder.encode_rgba(&pixels, 320, 180, false).unwrap();
            if uplink
                .publish(kind, frame, at, quality.interval())
                .await
                .is_err()
            {
                return Some(Instant::now());
            }
        }
        None
    });
    let mut remote_video = time::timeout(Duration::from_secs(4), viewer.incoming.recv())
        .await
        .unwrap()
        .unwrap();
    let mut decoder = SoftwareDecoder::new().unwrap();
    time::timeout(Duration::from_secs(4), async {
        loop {
            let frame = remote_video.next_frame().await.unwrap();
            if let Some(image) = decoder.decode(&frame.data).unwrap() {
                assert_eq!((image.width, image.height), (320, 180));
                break;
            }
        }
    })
    .await
    .unwrap();
    (publication_id, frames)
}

async fn stop_video_sender(
    frames: JoinHandle<Option<Instant>>,
    revocation_started: Option<Instant>,
) {
    frames.abort();
    match frames.await {
        Ok(Some(failed_at)) => assert!(
            revocation_started.is_some_and(|start| failed_at >= start),
            "video sender disconnected unexpectedly"
        ),
        Ok(None) => {}
        Err(error) => assert!(error.is_cancelled(), "video sender failed: {error}"),
    }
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

    let (private, private_task) = serve(fixture.internal.clone()).await;
    let network = MediaNetwork::from_env().unwrap();
    let node = Sfu::authenticated(
        NodeAuthorizer::new(&format!("http://{private}"), fixture.node.clone()).unwrap(),
        network.clone(),
    );
    let (public, public_task) = serve(fixture.public.clone().merge(node.signaling_router())).await;
    let provider = |account: &Value, room| {
        GrantProvider::new(
            &format!("http://{public}"),
            value(account, "token").into(),
            community_id,
            room,
        )
        .unwrap()
    };
    let media = public;
    let url = format!("ws://{media}/voice/{room_id}");
    let other_url = format!("ws://{media}/voice/{other_id}");
    let grant = provider(&owner, room_id).issue().await.unwrap();

    let denied =
        VoiceSession::connect_account_with_video(&url, &provider(&outsider, room_id), &network)
            .await;
    assert!(
        matches!(denied, Err(error) if matches!(error.downcast_ref(), Some(AdmissionError::Denied)))
    );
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
        VoiceSession::connect_account_with_video(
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
    let first_id = value(&members[0]["user"], "id");
    let second_id = value(&members[1]["user"], "id");
    roster(&first.0, &[owner_id, first_id]).await;
    roster(&other.0, &[owner_id]).await;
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
    let mut second = ready(
        VoiceSession::connect_account_with_video(&url, &provider(&members[1], room_id), &network)
            .await,
    )
    .await;
    counts(&node, 2, 4).await;
    roster(&first.0, &[owner_id, first_id, second_id]).await;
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

    let first_video = first.0.take_video().unwrap();
    let mut second_video = second.0.take_video().unwrap();
    let (screen_id, frames) = video_flow(
        &first_video,
        &mut second_video,
        first_id,
        SourceKind::Screen,
    )
    .await;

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
    stop_video_sender(frames, Some(started)).await;
    time::timeout(
        Duration::from_secs(4),
        second_video
            .catalog
            .wait_for(|catalog| catalog.publications.iter().all(|p| p.id != screen_id)),
    )
    .await
    .unwrap()
    .unwrap();
    roster(&second.0, &[owner_id, second_id]).await;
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
    public_task.abort();
    private_task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires an isolated PostgreSQL database via RELAY_DATABASE_URL"]
async fn direct_call_uses_control_only_and_ends_on_revocation() {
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
            json!({"name":"Direct call test"}),
            201,
        )
        .await;
    let root = format!("/communities/{}", value(&community, "id"));
    let room = fixture
        .api(
            "POST",
            &format!("{root}/channels"),
            Some(owner_token),
            json!({"name":"Direct","kind":"voice","minimum_role":"member"}),
            201,
        )
        .await;
    let restricted = fixture
        .api(
            "POST",
            &format!("{root}/channels"),
            Some(owner_token),
            json!({"name":"Restricted","kind":"voice","minimum_role":"owner"}),
            201,
        )
        .await;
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
    let partner = &members[0];
    let partner_id = value(&partner["user"], "id");
    let owner_id = value(&owner["user"], "id");
    let control = crate::api::App::new(fixture.pool.clone(), None)
        .await
        .unwrap();
    let (address, server) = serve(crate::api::public(control)).await;
    let direct_url = |room: &Value| {
        format!(
            "ws://{address}/api/v1{root}/channels/{}/direct-call",
            value(room, "id")
        )
    };
    let url = direct_url(&room);
    let bind = std::net::Ipv4Addr::LOCALHOST.into();
    let denied =
        VoiceSession::connect_direct(&direct_url(&restricted), value(partner, "token"), bind).await;
    assert!(
        matches!(denied, Err(error) if error.is::<relay_media_server::client::MissingVoiceEndpoint>())
    );

    let (first, second) = tokio::join!(
        VoiceSession::connect_direct(&url, owner_token, bind),
        VoiceSession::connect_direct(&url, value(partner, "token"), bind),
    );
    let (mut first, mut second) = tokio::join!(ready(first), ready(second));
    roster(&first.0, &[owner_id, partner_id]).await;
    roster(&second.0, &[owner_id, partner_id]).await;
    let full = VoiceSession::connect_direct(&url, value(&members[1], "token"), bind).await;
    assert!(
        matches!(full, Err(error) if error.downcast_ref::<DirectCallError>().is_some_and(|error| error.0 == "direct_call_full"))
    );
    let duplicate = VoiceSession::connect_direct(&url, owner_token, bind).await;
    assert!(
        matches!(duplicate, Err(error) if error.downcast_ref::<DirectCallError>().is_some_and(|error| error.0 == "direct_call_already_joined"))
    );

    tokio::join!(
        audio_flow(&first.0, &mut second.1, owner_id),
        audio_flow(&second.0, &mut first.1, partner_id)
    );
    assert_eq!(first.0.stats().await.turn_relay, Some(false));
    assert_eq!(second.0.stats().await.turn_relay, Some(false));
    let mut first_video = first.0.take_video().unwrap();
    let mut second_video = second.0.take_video().unwrap();
    let (screen_id, screen) = video_flow(
        &first_video,
        &mut second_video,
        owner_id,
        SourceKind::Screen,
    )
    .await;
    stop_video_sender(screen, None).await;
    first_video.set_intent_with_audio(false, true, true, Vec::new());
    time::timeout(
        Duration::from_secs(4),
        second_video.catalog.wait_for(|catalog| {
            catalog
                .publications
                .iter()
                .any(|publication| publication.id == screen_id && publication.has_audio)
        }),
    )
    .await
    .unwrap()
    .unwrap();
    let shared_audio = VoiceEncoder::new()
        .unwrap()
        .encode(&[0.1; FRAME_SAMPLES])
        .unwrap();
    let share_stream = format!("share-{screen_id}");
    time::timeout(Duration::from_secs(4), async {
        let mut tick = time::interval(Duration::from_millis(20));
        loop {
            tick.tick().await;
            first_video
                .publisher
                .publish_audio(shared_audio.clone(), Instant::now(), 0)
                .await
                .unwrap();
            if second
                .1
                .try_recv()
                .is_ok_and(|packet| packet.participant.as_ref() == share_stream)
            {
                break;
            }
        }
    })
    .await
    .expect("screen audio must arrive on its separate direct track");
    first_video.set_intent(false, false, Vec::new());
    time::timeout(
        Duration::from_secs(4),
        second_video
            .catalog
            .wait_for(|catalog| catalog.publications.is_empty()),
    )
    .await
    .unwrap()
    .unwrap();
    let (_, camera) = video_flow(
        &second_video,
        &mut first_video,
        partner_id,
        SourceKind::Camera,
    )
    .await;
    stop_video_sender(camera, None).await;

    fixture
        .api(
            "DELETE",
            &format!("{root}/members/{partner_id}"),
            Some(owner_token),
            Value::Null,
            204,
        )
        .await;
    time::timeout(Duration::from_secs(6), async {
        for peer in [&mut first, &mut second] {
            while peer.1.recv().await.is_some() {}
            assert!(!peer.0.media_connected());
        }
    })
    .await
    .expect("revocation must close both media sessions");
    assert!(first.0.publish(Vec::new().into()).await.is_err());
    assert!(
        second_video
            .publisher
            .publish(
                SourceKind::Camera,
                Vec::new().into(),
                Instant::now(),
                Duration::from_millis(20)
            )
            .await
            .is_err()
    );

    let (first, replacement) = tokio::join!(
        VoiceSession::connect_direct(&url, owner_token, bind),
        VoiceSession::connect_direct(&url, value(&members[1], "token"), bind),
    );
    let (first, replacement) = tokio::join!(ready(first), ready(replacement));
    first.0.close().await;
    replacement.0.close().await;
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires isolated PostgreSQL and runs a timed network stability check"]
async fn direct_call_stays_live_and_resumes_signaling_with_the_same_peers() {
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
            json!({"name":"Direct stability"}),
            201,
        )
        .await;
    let root = format!("/communities/{}", value(&community, "id"));
    let room = fixture
        .api(
            "POST",
            &format!("{root}/channels"),
            Some(owner_token),
            json!({"name":"Direct stability","kind":"voice","minimum_role":"member"}),
            201,
        )
        .await;
    let invite = fixture
        .api(
            "POST",
            &format!("{root}/invitations"),
            Some(owner_token),
            Value::Null,
            201,
        )
        .await;
    let member = fixture
        .register(&username(), value(&invite, "token"), 201)
        .await;
    let member_token = value(&member, "token");
    let owner_id = value(&owner["user"], "id");
    let member_id = value(&member["user"], "id");

    let (control, server) = serve(fixture.public.clone()).await;
    let (forwarder, route, mut accepted, fault_proxy) = proxy(control).await;
    let channel = value(&room, "id");
    let path = format!("/api/v1{root}/channels/{channel}/direct-call");
    let owner_url = format!("ws://{forwarder}{path}");
    let member_url = format!("ws://{control}{path}");
    let bind = std::env::var("RELAY_TEST_DIRECT_BIND_IP").map_or_else(
        |_| std::net::Ipv4Addr::LOCALHOST.into(),
        |value| value.parse().expect("expected a local interface address"),
    );
    let waiting = tokio::spawn({
        let url = owner_url.clone();
        let token = owner_token.to_owned();
        async move { VoiceSession::connect_direct(&url, &token, bind).await }
    });
    time::timeout(Duration::from_secs(5), accepted.recv())
        .await
        .unwrap()
        .unwrap();
    time::sleep(Duration::from_secs(21)).await;
    assert!(
        !waiting.is_finished(),
        "the first participant should still be waiting after two heartbeat intervals"
    );
    let member_connection = VoiceSession::connect_direct(&member_url, member_token, bind);
    let (first, second) = tokio::join!(waiting, member_connection);
    let (mut first, mut second) = tokio::join!(ready(first.unwrap()), ready(second));
    let (sent, first_received, second_received) = sustained_audio(&mut first, &mut second).await;
    println!(
        "direct voice over 30 seconds: {sent} sent per peer, {first_received} and {second_received} received"
    );
    assert!(first_received * 100 >= sent * 98 && second_received * 100 >= sent * 98);
    assert_eq!(first.0.stats().await.turn_relay, Some(false));
    assert_eq!(second.0.stats().await.turn_relay, Some(false));

    let cut = Instant::now();
    route.send_replace(false);
    first.0.set_audio_state(VoiceAudioState {
        muted: true,
        deafened: false,
    });
    second.0.set_audio_state(VoiceAudioState {
        muted: false,
        deafened: true,
    });
    let mut first_video = first.0.take_video().unwrap();
    let second_video = second.0.take_video().unwrap();
    second_video.set_intent(true, false, Vec::new());
    let (during_cut, reverse, ()) = tokio::join!(
        audio_flow(&first.0, &mut second.1, owner_id),
        audio_flow(&second.0, &mut first.1, member_id),
        time::sleep(Duration::from_millis(800)),
    );
    assert_eq!(first.0.stats().await.signaling_resumes, 0);
    route.send_replace(true);
    let restored = Instant::now();
    time::timeout(Duration::from_secs(5), async {
        accepted.recv().await.unwrap();
        while first.0.stats().await.signaling_resumes != 1 {
            time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the same call must restore signaling without rejoining");
    println!(
        "signaling outage {:?}, restored {:?} after the path reopened; audio decoded during the outage in {during_cut:?} and {reverse:?}",
        cut.elapsed(),
        restored.elapsed()
    );
    assert_eq!(first.0.stats().await.negotiations, 1);
    assert_eq!(second.0.stats().await.negotiations, 1);
    roster(&first.0, &[owner_id, member_id]).await;
    roster(&second.0, &[owner_id, member_id]).await;
    let mut owner_roster = first.0.voice_roster();
    let mut member_roster = second.0.voice_roster();
    time::timeout(Duration::from_secs(5), async {
        owner_roster
            .wait_for(|roster| {
                roster
                    .audio_states
                    .get(member_id)
                    .is_some_and(|state| state.deafened)
            })
            .await
            .unwrap();
        member_roster
            .wait_for(|roster| {
                roster
                    .audio_states
                    .get(owner_id)
                    .is_some_and(|state| state.muted)
            })
            .await
            .unwrap();
        first_video
            .catalog
            .wait_for(|catalog| {
                catalog.publications.iter().any(|publication| {
                    publication.user_id == member_id
                        && publication.kind == SourceKind::Camera.wire() as i32
                })
            })
            .await
            .unwrap();
    })
    .await
    .expect("both peers must receive voice and video state changes made during the outage");
    let (_, camera) = video_flow(
        &second_video,
        &mut first_video,
        member_id,
        SourceKind::Camera,
    )
    .await;
    stop_video_sender(camera, None).await;

    route.send_replace(false);
    time::timeout(Duration::from_secs(16), async {
        for peer in [&mut first, &mut second] {
            while peer.1.recv().await.is_some() {}
            assert!(!peer.0.media_connected());
        }
    })
    .await
    .expect("both peers must close after the signaling grace period expires");
    route.send_replace(true);
    let (fresh_first, fresh_second) = tokio::join!(
        VoiceSession::connect_direct(&owner_url, owner_token, bind),
        VoiceSession::connect_direct(&member_url, member_token, bind),
    );
    let (first, mut second) = tokio::join!(ready(fresh_first), ready(fresh_second));
    first.0.close().await;
    time::timeout(Duration::from_secs(6), async {
        while second.1.recv().await.is_some() {}
    })
    .await
    .expect("leaving should close the remaining peer");
    assert!(!second.0.media_connected());
    second.0.close().await;
    fault_proxy.abort();
    server.abort();
}

async fn sustained_audio(first: &mut Peer, second: &mut Peer) -> (usize, usize, usize) {
    let samples =
        std::array::from_fn::<_, FRAME_SAMPLES, _>(|sample| (sample as f32 * 0.071).sin() * 0.1);
    let frame = VoiceEncoder::new().unwrap().encode(&samples).unwrap();
    let mut tick = time::interval(Duration::from_millis(20));
    tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    let end = Instant::now() + Duration::from_secs(30);
    let (mut sent, mut first_received, mut second_received) = (0, 0, 0);
    while Instant::now() < end {
        tick.tick().await;
        let (one, two) = tokio::join!(
            first.0.publish(frame.clone()),
            second.0.publish(frame.clone())
        );
        one.unwrap();
        two.unwrap();
        sent += 1;
        while first.1.try_recv().is_ok() {
            first_received += 1;
        }
        while second.1.try_recv().is_ok() {
            second_received += 1;
        }
    }
    time::sleep(Duration::from_millis(100)).await;
    while first.1.try_recv().is_ok() {
        first_received += 1;
    }
    while second.1.try_recv().is_ok() {
        second_received += 1;
    }
    (sent, first_received, second_received)
}
