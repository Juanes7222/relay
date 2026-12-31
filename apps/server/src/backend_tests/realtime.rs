use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};

use axum::serve::ListenerExt;
use futures_util::{SinkExt, StreamExt};
use prost::Message as _;
use relay_client_sdk::{Client, Status};
use relay_protocol::v1::{
    ClientHello, Envelope, MAX_REALTIME_BYTES, PROTOCOL_MAJOR, SubscribeText, envelope::Payload,
};
use serde_json::{Value, json};
use tokio::{
    net::{TcpListener, TcpSocket, TcpStream},
    sync::watch,
    task::JoinHandle,
    time,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, client_async, connect_async,
    tungstenite::{Message, client::IntoClientRequest, error::Error},
};
use uuid::Uuid;

use super::{Fixture, username, value};

const TIMEOUT: Duration = Duration::from_secs(10);

struct Run {
    fixture: Fixture,
    address: SocketAddr,
    server: JoinHandle<()>,
    community: String,
    room: Uuid,
    owner: String,
    member: String,
    reader: String,
    reader_id: Uuid,
    outsider: String,
}

impl Run {
    async fn new() -> Self {
        let fixture = Fixture::new().await;
        let invite = fixture.site_invite().await;
        let owner = fixture
            .register(&username(), value(&invite, "token"), 201)
            .await;
        let owner = value(&owner, "token").to_owned();
        let community = fixture
            .api(
                "POST",
                "/communities",
                Some(&owner),
                json!({"name":"Text tests"}),
                201,
            )
            .await;
        let community = format!("/communities/{}", value(&community, "id"));
        let channel = fixture
            .api(
                "POST",
                &format!("{community}/channels"),
                Some(&owner),
                json!({"name":"Chat","kind":"text","minimum_role":"member"}),
                201,
            )
            .await;
        let room = value(&channel, "id").parse().unwrap();
        let mut users = Vec::new();
        for _ in 0..2 {
            let invite = fixture
                .api(
                    "POST",
                    &format!("{community}/invitations"),
                    Some(&owner),
                    serde_json::Value::Null,
                    201,
                )
                .await;
            users.push(
                fixture
                    .register(&username(), value(&invite, "token"), 201)
                    .await,
            );
        }
        let invite = fixture.site_invite().await;
        let outsider = fixture
            .register(&username(), value(&invite, "token"), 201)
            .await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = fixture.public.clone();
        let server = tokio::spawn(async move {
            axum::serve(listener.tap_io(crate::tune_public_stream), router)
                .await
                .unwrap();
        });
        Self {
            fixture,
            address,
            server,
            community,
            room,
            owner,
            member: value(&users[0], "token").into(),
            reader: value(&users[1], "token").into(),
            reader_id: value(&users[1]["user"], "id").parse().unwrap(),
            outsider: value(&outsider, "token").into(),
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.fixture.realtime.shutdown();
        self.server.abort();
    }
}

fn endpoint(address: SocketAddr) -> String {
    format!("ws://{address}/api/v1/realtime")
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn direct_threads_and_files_require_membership_and_preserve_delivery() {
    use relay_client_sdk::control::Control;
    use relay_protocol::control::{
        CHAT_ATTACHMENT_DIGEST, DirectThread, MAX_CHAT_ATTACHMENT_BYTES,
    };

    let run = Run::new().await;
    let fixture = &run.fixture;
    let owner = fixture
        .api("GET", "/me", Some(&run.owner), Value::Null, 200)
        .await;
    let owner_id = value(&owner, "id");
    let to_reader = format!("/direct-threads/{}", run.reader_id);
    let to_owner = format!("/direct-threads/{owner_id}");
    fixture
        .api("POST", &to_reader, Some(&run.owner), Value::Null, 404)
        .await;
    fixture
        .api(
            "POST",
            &format!("/friends/{}", run.reader_id),
            Some(&run.owner),
            Value::Null,
            204,
        )
        .await;
    fixture
        .api("POST", &to_reader, Some(&run.owner), Value::Null, 404)
        .await;
    fixture
        .api(
            "PUT",
            &format!("/friends/{owner_id}"),
            Some(&run.reader),
            Value::Null,
            204,
        )
        .await;
    let (first, second) = tokio::join!(
        fixture.api("POST", &to_reader, Some(&run.owner), Value::Null, 200),
        fixture.api("POST", &to_owner, Some(&run.reader), Value::Null, 200),
    );
    let thread: DirectThread = serde_json::from_value(first).unwrap();
    assert_eq!(second["id"], thread.id.to_string());
    let catalog = fixture
        .api("GET", "/direct-threads", Some(&run.owner), Value::Null, 200)
        .await;
    assert_eq!(catalog["items"].as_array().unwrap().len(), 1);
    let catalog = fixture
        .api("GET", "/communities", Some(&run.owner), Value::Null, 200)
        .await;
    assert_eq!(catalog["items"].as_array().unwrap().len(), 1);
    fixture
        .api(
            "GET",
            &format!("/communities/{}", thread.community_id),
            Some(&run.owner),
            Value::Null,
            404,
        )
        .await;
    let other_threads = fixture
        .api(
            "GET",
            "/direct-threads",
            Some(&run.member),
            Value::Null,
            200,
        )
        .await;
    assert_eq!(other_threads["items"], json!([]));

    let url = endpoint(run.address);
    let mut sender = Client::start(&url, &run.owner).unwrap();
    let mut recipient = Client::start(&url, &run.reader).unwrap();
    let mut other = Client::start(&url, &run.member).unwrap();
    connected(&mut recipient, thread.id).await;
    let denied = other.subscribe(thread.id, Some(0)).unwrap();
    assert!(
        matches!(response(&mut other, denied).await, Payload::RealtimeError(error) if error.code == "not_found")
    );
    let secret = sender
        .create(thread.id, Uuid::new_v4(), "Private conversation".into())
        .unwrap();
    assert!(matches!(
        response(&mut sender, secret).await,
        Payload::TextAccepted(_)
    ));
    let delivered = until(&mut recipient, |event| {
        matches!(event.payload, Some(Payload::TextCreated(_)))
    })
    .await;
    assert!(
        matches!(delivered.payload, Some(Payload::TextCreated(created))
        if created.message.as_ref().is_some_and(|m| m.text == "Private conversation"))
    );

    let origin = format!("http://{}", run.address);
    let control = Control::new(&origin).unwrap();
    let png = sample_png();
    let key = Uuid::new_v4();
    let message = control
        .upload_chat_file(&run.owner, thread.id, key, "diagram.png", png.clone())
        .await
        .unwrap();
    assert_eq!(message.sequence, 2);
    let attachment = message.attachment.as_deref().unwrap();
    assert!(attachment.image);
    assert_eq!(attachment.name, "diagram.png");
    let retry = control
        .upload_chat_file(&run.owner, thread.id, key, "diagram.png", png.clone())
        .await
        .unwrap();
    assert_eq!(retry.id, message.id);
    let changed = control
        .upload_chat_file(
            &run.owner,
            thread.id,
            key,
            "diagram.png",
            b"different".to_vec(),
        )
        .await;
    assert!(matches!(
        changed,
        Err(relay_client_sdk::control::Error::Rejected { status: 409, .. })
    ));
    let delivered = until(&mut recipient, |event| {
        matches!(&event.payload, Some(Payload::TextCreated(created))
        if created.message.as_ref().is_some_and(|m| m.sequence == 2))
    })
    .await;
    assert!(
        matches!(delivered.payload, Some(Payload::TextCreated(created)) if created.message.as_ref() == Some(&message))
    );
    assert_eq!(
        control
            .download_chat_file(&run.reader, thread.id, 2, attachment)
            .await
            .unwrap(),
        png
    );
    let mut corrupted_metadata = attachment.clone();
    corrupted_metadata.sha256 = "f".repeat(64);
    assert!(matches!(
        control
            .download_chat_file(&run.reader, thread.id, 2, &corrupted_metadata)
            .await,
        Err(relay_client_sdk::control::Error::Response)
    ));
    assert!(matches!(
        control
            .download_chat_file(&run.member, thread.id, 2, attachment)
            .await,
        Err(relay_client_sdk::control::Error::Rejected { status: 404, .. })
    ));

    let mut bad_url =
        reqwest::Url::parse(&format!("{origin}/api/v1/text/{}/files", thread.id)).unwrap();
    bad_url
        .query_pairs_mut()
        .append_pair("name", "bad.bin")
        .append_pair("key", &Uuid::new_v4().to_string());
    let invalid = reqwest::Client::new()
        .post(bad_url)
        .bearer_auth(&run.owner)
        .header(CHAT_ATTACHMENT_DIGEST, "0".repeat(64))
        .body(vec![3, 4, 5])
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), 400);
    let too_large = axum::http::Request::builder()
        .method("POST")
        .uri(format!(
            "/api/v1/text/{}/files?name=big.bin&key={}",
            thread.id,
            Uuid::new_v4()
        ))
        .header("authorization", format!("Bearer {}", run.owner))
        .header(
            "content-length",
            (MAX_CHAT_ATTACHMENT_BYTES + 1).to_string(),
        )
        .body(axum::body::Body::empty())
        .unwrap();
    let rejected = tower::ServiceExt::oneshot(fixture.public.clone(), too_large)
        .await
        .unwrap();
    assert_eq!(rejected.status(), 413);

    let file = control
        .upload_chat_file(
            &run.owner,
            run.room,
            Uuid::new_v4(),
            "notes.txt",
            b"example file".to_vec(),
        )
        .await
        .unwrap();
    assert!(!file.attachment.as_ref().unwrap().image);
    assert_eq!(
        control
            .download_chat_file(
                &run.member,
                run.room,
                1,
                file.attachment.as_deref().unwrap()
            )
            .await
            .unwrap(),
        b"example file"
    );
    fixture
        .api(
            "DELETE",
            &format!("/friends/{}", run.reader_id),
            Some(&run.owner),
            Value::Null,
            204,
        )
        .await;
    let denied = recipient.history(thread.id, None, 12).unwrap();
    assert!(
        matches!(response(&mut recipient, denied).await, Payload::RealtimeError(error) if error.code == "not_found")
    );
    assert!(matches!(
        control
            .download_chat_file(&run.reader, thread.id, 2, attachment)
            .await,
        Err(relay_client_sdk::control::Error::Rejected { status: 404, .. })
    ));
    let closed = fixture
        .api(
            "GET",
            "/direct-threads",
            Some(&run.reader),
            Value::Null,
            200,
        )
        .await;
    assert_eq!(closed["items"], json!([]));
}

fn sample_png() -> Vec<u8> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==").unwrap()
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn replies_edits_and_search_preserve_identity_order_and_channel_access() {
    let run = Run::new().await;
    let fixture = &run.fixture;
    let mut author = Client::start(&endpoint(run.address), &run.owner).unwrap();
    let mut reader = Client::start(&endpoint(run.address), &run.reader).unwrap();
    connected(&mut reader, run.room).await;
    let original_key = Uuid::new_v4();
    let send = author
        .create(run.room, original_key, "Original launch notes".into())
        .unwrap();
    let Payload::TextAccepted(receipt) = response(&mut author, send).await else {
        panic!("missing receipt")
    };
    let original = receipt.message.unwrap();
    let reply_key = Uuid::new_v4();
    for _ in 0..2 {
        let send = reader
            .create_reply(run.room, reply_key, "Following up".into(), Some(1))
            .unwrap();
        let Payload::TextAccepted(receipt) = response(&mut reader, send).await else {
            panic!("missing reply receipt")
        };
        let reply = receipt.message.unwrap();
        assert_eq!(reply.sequence, 2);
        let anchor = reply.reply.unwrap();
        assert_eq!(anchor.sequence, 1);
        assert_eq!(anchor.excerpt, original.text);
    }
    let mismatch = reader
        .create(run.room, reply_key, "Following up".into())
        .unwrap();
    assert!(
        matches!(response(&mut reader, mismatch).await, Payload::RealtimeError(e) if e.code == "idempotency_conflict")
    );
    let missing = reader
        .create_reply(run.room, Uuid::new_v4(), "Invalid target".into(), Some(999))
        .unwrap();
    assert!(
        matches!(response(&mut reader, missing).await, Payload::RealtimeError(e) if e.code == "invalid_reply")
    );
    let other = fixture
        .api(
            "POST",
            &format!("{}/channels", run.community),
            Some(&run.owner),
            json!({"name":"Other history", "kind":"text", "minimum_role":"member"}),
            201,
        )
        .await;
    let other: Uuid = value(&other, "id").parse().unwrap();
    let wrong_channel = author
        .create_reply(other, Uuid::new_v4(), "Cross channel".into(), Some(1))
        .unwrap();
    assert!(
        matches!(response(&mut author, wrong_channel).await, Payload::RealtimeError(e) if e.code == "invalid_reply")
    );

    // The result must be outside the first live history page.
    for i in 0..13 {
        let send = author
            .create(
                run.room,
                Uuid::new_v4(),
                format!("Release checklist item {i}"),
            )
            .unwrap();
        assert!(matches!(
            response(&mut author, send).await,
            Payload::TextAccepted(_)
        ));
    }
    let channel = format!("/text/{}", run.room);
    let search = format!("{channel}/search");
    let found = fixture
        .api(
            "POST",
            &search,
            Some(&run.reader),
            json!({"query":"launch notes"}),
            200,
        )
        .await;
    assert_eq!(found["messages"][0]["id"], original.id);
    let page = fixture
        .api(
            "POST",
            &search,
            Some(&run.reader),
            json!({"query":"release checklist"}),
            200,
        )
        .await;
    assert_eq!(page["messages"].as_array().unwrap().len(), 12);
    let tail = fixture
        .api(
            "POST",
            &search,
            Some(&run.reader),
            json!({"query":"release checklist", "before":page["next_before"]}),
            200,
        )
        .await;
    assert_eq!(tail["messages"][0]["sequence"], 3);
    assert_eq!(tail["next_before"], Value::Null);
    let filtered = fixture
        .api(
            "POST",
            &search,
            Some(&run.reader),
            json!({"query":"launch", "author":original.author_username}),
            200,
        )
        .await;
    assert_eq!(filtered["messages"].as_array().unwrap().len(), 1);
    fixture
        .api(
            "POST",
            &search,
            Some(&run.outsider),
            json!({"query":"launch"}),
            404,
        )
        .await;

    let edit = format!("{channel}/messages/1");
    let change = json!({"text":"Revised deployment notes", "revision":0});
    fixture
        .api("PUT", &edit, Some(&run.reader), change.clone(), 404)
        .await;
    for _ in 0..2 {
        let updated = fixture
            .api("PUT", &edit, Some(&run.owner), change.clone(), 200)
            .await;
        assert_eq!(updated["id"], original.id);
        assert_eq!(updated["sequence"], 1);
        assert_eq!(updated["revision"], 1);
    }
    fixture
        .api(
            "PUT",
            &edit,
            Some(&run.owner),
            json!({"text":"Stale overwrite","revision":0}),
            409,
        )
        .await;
    let retry = author
        .create(run.room, original_key, original.text)
        .unwrap();
    assert!(
        matches!(response(&mut author, retry).await, Payload::TextAccepted(a)
        if a.message.as_ref().is_some_and(|m| m.sequence == 1 && m.text == "Revised deployment notes"))
    );
    let edits = format!("{channel}/revisions");
    let changed = fixture
        .api(
            "POST",
            &edits,
            Some(&run.reader),
            json!([[1, 0], [2, 0]]),
            200,
        )
        .await;
    assert_eq!(changed.as_array().unwrap().len(), 1);
    assert_eq!(changed[0]["text"], "Revised deployment notes");
    assert_eq!(
        fixture
            .api("POST", &edits, Some(&run.reader), json!([[1, 1]]), 200)
            .await,
        json!([])
    );
    assert_eq!(
        fixture
            .api("POST", &edits, Some(&run.outsider), json!([[1, 0]]), 200)
            .await,
        json!([])
    );
    let context = fixture
        .api(
            "GET",
            &format!("{channel}/context/2"),
            Some(&run.reader),
            Value::Null,
            200,
        )
        .await;
    assert_eq!(context["messages"][0]["reply"]["sequence"], 1);
    assert_eq!(context["messages"][1]["text"], "Revised deployment notes");
    let found = fixture
        .api(
            "POST",
            &search,
            Some(&run.reader),
            json!({"query":"deployment"}),
            200,
        )
        .await;
    assert_eq!(found["messages"][0]["sequence"], 1);
    let old = fixture
        .api(
            "POST",
            &search,
            Some(&run.reader),
            json!({"query":"launch"}),
            200,
        )
        .await;
    assert_eq!(old["messages"], json!([]));
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn text_activity_counts_background_channels_and_keeps_read_marks_monotonic() {
    let run = Run::new().await;
    let fixture = &run.fixture;
    let reader = fixture
        .api("GET", "/me", Some(&run.reader), Value::Null, 200)
        .await;
    let name = value(&reader, "username");
    let channel_path = format!("{}/channels", run.community);
    let extra = fixture
        .api(
            "POST",
            &channel_path,
            Some(&run.owner),
            json!({"name":"Background", "kind":"text", "minimum_role":"member"}),
            201,
        )
        .await;
    let extra_id: Uuid = value(&extra, "id").parse().unwrap();
    let restricted = fixture
        .api(
            "POST",
            &channel_path,
            Some(&run.owner),
            json!({"name":"Restricted", "kind":"text", "minimum_role":"admin"}),
            201,
        )
        .await;
    let restricted_id: Uuid = value(&restricted, "id").parse().unwrap();
    let mut owner = Client::start(&endpoint(run.address), &run.owner).unwrap();
    let mut author = Client::start(&endpoint(run.address), &run.reader).unwrap();
    for (own, channel, body, sequence) in [
        (false, run.room, "ordinary".to_owned(), 1),
        (
            false,
            extra_id,
            format!("Hey (@{}), @{}", name.to_uppercase(), name),
            1,
        ),
        (
            false,
            extra_id,
            format!("email@{name}.com @@{name} @{name}_suffix"),
            2,
        ),
        (true, extra_id, format!("My own message @{name}"), 3),
        (false, restricted_id, format!("@{name}"), 1),
    ] {
        let client = if own { &mut author } else { &mut owner };
        let key = Uuid::new_v4();
        for _ in 0..2 {
            let request = client.create(channel, key, body.clone()).unwrap();
            assert!(
                matches!(response(client, request).await, Payload::TextAccepted(ack)
                if ack.message.as_ref().is_some_and(|message| message.sequence == sequence))
            );
        }
    }
    let path = "/text/activity";
    let request = json!([
        {"channel_id":extra_id},
        {"channel_id":run.room},
        {"channel_id":restricted_id, "read_through":1},
    ]);
    let result = fixture
        .api("POST", path, Some(&run.reader), request.clone(), 200)
        .await;
    let rows: Vec<relay_protocol::control::TextActivity> = serde_json::from_value(result).unwrap();
    assert_eq!(rows.len(), 2);
    let extra = rows.iter().find(|row| row.channel_id == extra_id).unwrap();
    assert_eq!(
        (
            extra.head,
            extra.unread,
            extra.mentions,
            extra.latest_unread,
            extra.latest_mention
        ),
        (3, 2, 1, 2, 1)
    );
    let active = rows.iter().find(|row| row.channel_id == run.room).unwrap();
    assert_eq!((active.unread, active.mentions), (1, 0));
    assert_eq!(
        fixture
            .api("POST", path, Some(&run.outsider), request, 200)
            .await,
        json!([])
    );
    fixture
        .api("POST", path, None, json!([{"channel_id":extra_id}]), 401)
        .await;
    fixture
        .api(
            "POST",
            path,
            Some(&run.reader),
            json!([{"channel_id":extra_id}, {"channel_id":extra_id}]),
            400,
        )
        .await;

    for (request, expected_read, expected_unread) in
        [(1u64, 1, 1), (0, 1, 1), (1000, 3, 0), (1, 3, 0)]
    {
        let result = fixture
            .api(
                "POST",
                path,
                Some(&run.reader),
                json!([{"channel_id":extra_id,"read_through":request}]),
                200,
            )
            .await;
        assert_eq!(result[0]["read_through"], expected_read);
        assert_eq!(result[0]["unread"], expected_unread);
        assert_eq!(result[0]["mentions"], 0);
    }
    assert_eq!(
        fixture
            .api(
                "POST",
                path,
                Some(&run.member),
                json!([{"channel_id":extra_id}]),
                200
            )
            .await[0]["read_through"],
        0
    );
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn slash_commands_enforce_scope_and_deliver_one_durable_result() {
    let run = Run::new().await;
    let fixture = &run.fixture;
    let commands = format!("{}/commands", run.community);
    let welcome = format!("{commands}/welcome");
    let room_catalog = format!("{}/channels/{}/commands", run.community, run.room);
    let other = fixture
        .api(
            "POST",
            &format!("{}/channels", run.community),
            Some(&run.owner),
            json!({"name":"Other","kind":"text","minimum_role":"member"}),
            201,
        )
        .await;
    let other_room: Uuid = value(&other, "id").parse().unwrap();
    let settings = json!({
        "description":"Welcome someone", "response":"Welcome, {text}!",
        "minimum_role":"admin", "channel_id":run.room, "enabled":true,
    });

    fixture
        .api("POST", &welcome, Some(&run.member), settings.clone(), 403)
        .await;
    fixture
        .api("GET", &commands, Some(&run.member), Value::Null, 403)
        .await;
    fixture
        .api("POST", &welcome, Some(&run.owner), settings.clone(), 201)
        .await;
    fixture
        .api("POST", &welcome, Some(&run.owner), settings.clone(), 409)
        .await;
    fixture
        .api("GET", &room_catalog, Some(&run.outsider), Value::Null, 404)
        .await;
    let member_entries = fixture
        .api("GET", &room_catalog, Some(&run.member), Value::Null, 200)
        .await;
    assert!(!has_slash_command(&member_entries, "welcome"));
    assert!(has_slash_command(&member_entries, "roll"));
    let owner_entries = fixture
        .api("GET", &room_catalog, Some(&run.owner), Value::Null, 200)
        .await;
    assert!(has_slash_command(&owner_entries, "welcome"));

    let endpoint = endpoint(run.address);
    let mut owner = Client::start(&endpoint, &run.owner).unwrap();
    let mut member = Client::start(&endpoint, &run.member).unwrap();
    let mut outsider = Client::start(&endpoint, &run.outsider).unwrap();
    connected(&mut member, run.room).await;
    for (client, room, code) in [
        (&mut owner, other_room, "command_unavailable"),
        (&mut member, run.room, "command_unavailable"),
        (&mut outsider, run.room, "not_found"),
    ] {
        let denied = client
            .invoke_slash(room, Uuid::new_v4(), "welcome".into(), "Relay".into())
            .unwrap();
        assert!(
            matches!(response(client, denied).await, Payload::RealtimeError(error) if error.code == code)
        );
    }
    let key = Uuid::new_v4();
    let request = owner
        .invoke_slash(run.room, key, "welcome".into(), "Relay".into())
        .unwrap();
    let Payload::TextAccepted(ack) = response(&mut owner, request).await else {
        panic!("expected command acknowledgement")
    };
    let posted = ack.message.unwrap();
    assert_eq!(posted.text, "Welcome, Relay!");
    let event = until(&mut member, |event| {
        matches!(event.payload, Some(Payload::TextCreated(_)))
    })
    .await;
    assert!(
        matches!(event.payload, Some(Payload::TextCreated(created)) if created.message.as_ref() == Some(&posted))
    );

    let mut disabled = settings;
    disabled["enabled"] = json!(false);
    fixture
        .api("PUT", &welcome, Some(&run.owner), disabled, 200)
        .await;
    let key_retry = owner
        .invoke_slash(run.room, key, "welcome".into(), "Relay".into())
        .unwrap();
    assert!(
        matches!(response(&mut owner, key_retry).await, Payload::TextAccepted(ack) if ack.message.as_ref() == Some(&posted))
    );
    let key_changed = owner
        .invoke_slash(run.room, key, "welcome".into(), "other".into())
        .unwrap();
    assert!(
        matches!(response(&mut owner, key_changed).await, Payload::RealtimeError(error) if error.code == "idempotency_conflict")
    );
    let same_key_plain = owner.create(run.room, key, posted.text.clone()).unwrap();
    assert!(
        matches!(response(&mut owner, same_key_plain).await, Payload::RealtimeError(error) if error.code == "idempotency_conflict")
    );
    let disabled = owner
        .invoke_slash(run.room, Uuid::new_v4(), "welcome".into(), "Relay".into())
        .unwrap();
    assert!(
        matches!(response(&mut owner, disabled).await, Payload::RealtimeError(error) if error.code == "command_unavailable")
    );
    fixture
        .api("DELETE", &welcome, Some(&run.owner), Value::Null, 204)
        .await;

    let history = member.history(run.room, None, 12).unwrap();
    assert!(
        matches!(response(&mut member, history).await, Payload::TextHistory(history) if history.messages == [posted])
    );
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn slash_builtin_overrides_can_be_reset_and_rolls_are_idempotent() {
    let run = Run::new().await;
    let fixture = &run.fixture;
    let roll = format!("{}/commands/roll", run.community);
    let catalog = format!("{}/channels/{}/commands", run.community, run.room);
    fixture.api("PUT", &roll, Some(&run.owner), json!({
        "description":"Disabled for now", "response":null, "minimum_role":"member", "enabled":false,
    }), 200).await;
    let entries = fixture
        .api("GET", &catalog, Some(&run.member), Value::Null, 200)
        .await;
    assert!(!has_slash_command(&entries, "roll"));
    fixture
        .api("DELETE", &roll, Some(&run.owner), Value::Null, 204)
        .await;
    let entries = fixture
        .api("GET", &catalog, Some(&run.member), Value::Null, 200)
        .await;
    assert!(has_slash_command(&entries, "roll"));

    let mut member = Client::start(&endpoint(run.address), &run.member).unwrap();
    let key = Uuid::new_v4();
    let first = member
        .invoke_slash(run.room, key, "roll".into(), "20".into())
        .unwrap();
    let result = response(&mut member, first).await;
    let Payload::TextAccepted(ack) = &result else {
        panic!("expected roll acknowledgement")
    };
    let text = &ack.message.as_ref().unwrap().text;
    let (_, rolled) = text.split_once("Rolled ").unwrap();
    let (rolled, _) = rolled.split_once(" (d20)").unwrap();
    assert!((1..=20).contains(&rolled.parse::<u16>().unwrap()));
    let retry = member
        .invoke_slash(run.room, key, "roll".into(), "20".into())
        .unwrap();
    assert_eq!(response(&mut member, retry).await, result);
}

fn has_slash_command(entries: &Value, name: &str) -> bool {
    entries
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["name"] == name)
}

async fn until(client: &mut Client, check: impl Fn(&Envelope) -> bool) -> Envelope {
    time::timeout(TIMEOUT, async {
        loop {
            let event = client.recv().await.expect("client stopped");
            if check(&event) {
                return event;
            }
        }
    })
    .await
    .expect("expected realtime event")
}

async fn response(client: &mut Client, id: Uuid) -> Payload {
    until(client, |event| event.message_id == id.to_string())
        .await
        .payload
        .unwrap()
}

async fn connected(client: &mut Client, channel: Uuid) {
    let id = client.subscribe(channel, Some(0)).unwrap();
    assert!(matches!(response(client, id).await, Payload::TextSubscription(item) if item.active));
}

async fn presence(client: &mut Client, users: usize) {
    until(client, |event| matches!(&event.payload, Some(Payload::TextPresence(snapshot)) if snapshot.user_ids.len() == users)).await;
}

async fn messages(client: &mut Client, count: usize, after: u64) -> Vec<(u64, u128)> {
    let mut seen = Vec::new();
    for _ in 0..count {
        let event = until(client, |event| {
            matches!(&event.payload, Some(Payload::TextCreated(created))
                if created.message.as_ref().is_some_and(|message| message.sequence > after))
        })
        .await;
        let Some(Payload::TextCreated(created)) = event.payload else {
            unreachable!()
        };
        let message = created.message.unwrap();
        assert_eq!(event.message_id, message.id);
        assert_eq!(event.cursor, Some(message.sequence.to_string()));
        seen.push((
            message.sequence,
            unix_micros().saturating_sub(message.text.parse::<u128>().unwrap()),
        ));
    }
    seen
}

fn unix_micros() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros()
}

async fn proxy(target: SocketAddr) -> (SocketAddr, watch::Sender<bool>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (route, available) = watch::channel(true);
    let task = tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let mut available = available.clone();
            if !*available.borrow() {
                continue;
            }
            tokio::spawn(async move {
                let Ok(mut server) = TcpStream::connect(target).await else {
                    return;
                };
                crate::tune_public_stream(&mut server);
                crate::tune_public_stream(&mut client);
                tokio::select! {
                    _ = available.wait_for(|ready| !*ready) => {}
                    _ = tokio::io::copy_bidirectional(&mut client, &mut server) => {}
                }
            });
        }
    });
    (address, route, task)
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn realtime_group_delivery_history_and_reconnect() {
    let run = Run::new().await;
    let url = endpoint(run.address);
    let (bridge, route, proxy_task) = proxy(run.address).await;
    let mut owner = Client::start(&url, &run.owner).unwrap();
    let mut member = Client::start(&url, &run.member).unwrap();
    let mut reader = Client::start(&endpoint(bridge), &run.reader).unwrap();
    let mut outsider = Client::start(&url, &run.outsider).unwrap();
    connected(&mut owner, run.room).await;
    connected(&mut member, run.room).await;
    connected(&mut reader, run.room).await;
    presence(&mut owner, 3).await;
    let staff = run
        .fixture
        .api(
            "POST",
            &format!("{}/channels", run.community),
            Some(&run.owner),
            json!({"name":"Staff","kind":"text","minimum_role":"admin"}),
            201,
        )
        .await;
    let staff_id = value(&staff, "id").parse().unwrap();
    let denied = member.subscribe(staff_id, Some(0)).unwrap();
    assert!(
        matches!(response(&mut member, denied).await, Payload::RealtimeError(error) if error.code == "not_found")
    );
    let staff_message = owner
        .create(staff_id, Uuid::new_v4(), "isolated staff text".into())
        .unwrap();
    assert!(matches!(
        response(&mut owner, staff_message).await,
        Payload::TextAccepted(_)
    ));
    let denied = outsider.subscribe(run.room, Some(0)).unwrap();
    assert!(
        matches!(response(&mut outsider, denied).await, Payload::RealtimeError(error) if error.code == "not_found")
    );
    let denied = outsider.history(run.room, None, 3).unwrap();
    assert!(
        matches!(response(&mut outsider, denied).await, Payload::RealtimeError(error) if error.code == "not_found")
    );
    let denied = outsider
        .create(run.room, Uuid::new_v4(), "foreign write".into())
        .unwrap();
    assert!(
        matches!(response(&mut outsider, denied).await, Payload::RealtimeError(error) if error.code == "not_found")
    );

    let started = Instant::now();
    let key = Uuid::new_v4();
    let content = unix_micros().to_string();
    let first = owner.create(run.room, key, content.clone()).unwrap();
    for _ in 0..11 {
        owner
            .create(run.room, Uuid::new_v4(), unix_micros().to_string())
            .unwrap();
    }
    for _ in 0..12 {
        member
            .create(run.room, Uuid::new_v4(), unix_micros().to_string())
            .unwrap();
    }
    let delivery = messages(&mut reader, 24, 0).await;
    assert_eq!(
        delivery.iter().map(|item| item.0).collect::<Vec<_>>(),
        (1..=24).collect::<Vec<_>>()
    );
    let mut latency = delivery.into_iter().map(|item| item.1).collect::<Vec<_>>();
    latency.sort_unstable();
    println!(
        "text loopback burst: 24 messages, elapsed_ms={:.2}, messages_per_second={:.1}, p50_us={}, p95_us={}",
        started.elapsed().as_secs_f64() * 1000.0,
        24.0 / started.elapsed().as_secs_f64(),
        latency[11],
        latency[22],
    );
    let Payload::TextAccepted(ack) = response(&mut owner, first).await else {
        panic!("missing acceptance")
    };
    let retry = owner.create(run.room, key, content).unwrap();
    let Payload::TextAccepted(again) = response(&mut owner, retry).await else {
        panic!("missing retry acceptance")
    };
    assert_eq!(ack, again);
    let mismatch = owner.create(run.room, key, "changed body".into()).unwrap();
    assert!(
        matches!(response(&mut owner, mismatch).await, Payload::RealtimeError(error) if error.code == "idempotency_conflict")
    );

    let history = reader.history(run.room, None, 3).unwrap();
    let Payload::TextHistory(page) = response(&mut reader, history).await else {
        panic!("missing history")
    };
    assert_eq!(
        page.messages
            .iter()
            .map(|row| row.sequence)
            .collect::<Vec<_>>(),
        [24, 23, 22]
    );
    let history = reader.history(run.room, page.next_before, 3).unwrap();
    let Payload::TextHistory(page) = response(&mut reader, history).await else {
        panic!("missing history")
    };
    assert_eq!(
        page.messages
            .iter()
            .map(|row| row.sequence)
            .collect::<Vec<_>>(),
        [21, 20, 19]
    );

    let mut status = reader.status();
    let outage_started = Instant::now();
    route.send_replace(false);
    time::timeout(
        TIMEOUT,
        status.wait_for(|status| *status == Status::Reconnecting),
    )
    .await
    .unwrap()
    .unwrap();
    presence(&mut owner, 2).await;
    member
        .create(run.room, Uuid::new_v4(), unix_micros().to_string())
        .unwrap();
    member
        .create(run.room, Uuid::new_v4(), unix_micros().to_string())
        .unwrap();
    assert_eq!(
        messages(&mut owner, 2, 24)
            .await
            .iter()
            .map(|item| item.0)
            .collect::<Vec<_>>(),
        [25, 26]
    );
    if std::env::var_os("RELAY_TEST_TEXT_LONG_OUTAGE").is_some() {
        time::sleep_until(time::Instant::from_std(
            outage_started + Duration::from_secs(30),
        ))
        .await;
    }
    let recovery = Instant::now();
    route.send_replace(true);
    time::timeout(
        Duration::from_secs(35),
        status.wait_for(|status| *status == Status::Ready),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        messages(&mut reader, 2, 24)
            .await
            .iter()
            .map(|item| item.0)
            .collect::<Vec<_>>(),
        [25, 26]
    );
    println!(
        "text reconnection and replay: elapsed_ms={:.2}",
        recovery.elapsed().as_secs_f64() * 1000.0
    );
    presence(&mut owner, 3).await;

    run.fixture
        .api(
            "DELETE",
            &format!("{}/members/{}", run.community, run.reader_id),
            Some(&run.owner),
            serde_json::Value::Null,
            204,
        )
        .await;
    until(&mut reader, |event| matches!(&event.payload, Some(Payload::RealtimeError(error))
        if error.code == "subscription_revoked" && error.channel_id.as_deref() == Some(&run.room.to_string()))).await;
    let denied = reader.history(run.room, None, 1).unwrap();
    assert!(
        matches!(response(&mut reader, denied).await, Payload::RealtimeError(error) if error.code == "not_found")
    );

    run.fixture
        .api(
            "DELETE",
            "/sessions/current",
            Some(&run.member),
            serde_json::Value::Null,
            204,
        )
        .await;
    let mut status = member.status();
    time::timeout(
        TIMEOUT,
        status.wait_for(|status| *status == Status::AuthenticationRequired),
    )
    .await
    .unwrap()
    .unwrap();
    let total: i64 =
        sqlx::query_scalar("SELECT count(*) FROM relay.text_messages WHERE channel_id = $1")
            .bind(run.room)
            .fetch_one(&run.fixture.pool)
            .await
            .unwrap();
    assert_eq!(total, 26);
    proxy_task.abort();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn text_bursts_preserve_receipts_and_command_boundaries() {
    let run = Run::new().await;
    let other = run
        .fixture
        .api(
            "POST",
            &format!("{}/channels", run.community),
            Some(&run.owner),
            json!({"name":"Second","kind":"text","minimum_role":"member"}),
            201,
        )
        .await;
    let second = value(&other, "id").parse().unwrap();
    let mut writer = Client::start(&endpoint(run.address), &run.owner).unwrap();
    let key = Uuid::new_v4();
    let first = writer.create(run.room, key, "first".into()).unwrap();
    let retry = writer.create(run.room, key, "first".into()).unwrap();
    let changed = writer.create(run.room, key, "changed".into()).unwrap();
    let next = writer
        .create(run.room, Uuid::new_v4(), "next".into())
        .unwrap();
    let invalid = writer.create(run.room, Uuid::new_v4(), " ".into()).unwrap();
    let history = writer.history(run.room, None, 12).unwrap();
    let reused = writer.create(second, key, "first".into()).unwrap();
    let other = writer
        .create(second, Uuid::new_v4(), "other".into())
        .unwrap();
    let last = writer
        .create(run.room, Uuid::new_v4(), "last".into())
        .unwrap();

    let ack = response(&mut writer, first).await;
    assert!(
        matches!(&ack, Payload::TextAccepted(item) if item.message.as_ref().unwrap().sequence == 1)
    );
    assert_eq!(response(&mut writer, retry).await, ack);
    assert!(
        matches!(response(&mut writer, changed).await, Payload::RealtimeError(error) if error.code == "idempotency_conflict")
    );
    assert!(
        matches!(response(&mut writer, next).await, Payload::TextAccepted(item) if item.message.as_ref().unwrap().sequence == 2)
    );
    assert!(
        matches!(response(&mut writer, invalid).await, Payload::RealtimeError(error) if error.code == "invalid_text")
    );
    assert!(
        matches!(response(&mut writer, history).await, Payload::TextHistory(page) if page.messages.len() == 2 && page.messages[0].text == "next")
    );
    assert!(
        matches!(response(&mut writer, reused).await, Payload::RealtimeError(error) if error.code == "idempotency_conflict")
    );
    assert!(
        matches!(response(&mut writer, other).await, Payload::TextAccepted(item) if item.message.as_ref().unwrap().sequence == 1)
    );
    assert!(
        matches!(response(&mut writer, last).await, Payload::TextAccepted(item) if item.message.as_ref().unwrap().sequence == 3)
    );
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn text_single_message_delivery() {
    let run = Run::new().await;
    let url = endpoint(run.address);
    let (bridge, _route, proxy_task) = proxy(run.address).await;
    let mut writer = Client::start(&url, &run.owner).unwrap();
    let mut reader = Client::start(&endpoint(bridge), &run.reader).unwrap();
    connected(&mut writer, run.room).await;
    connected(&mut reader, run.room).await;
    presence(&mut writer, 2).await;
    let mut latency = Vec::new();
    for cursor in 0..32 {
        let id = writer
            .create(run.room, Uuid::new_v4(), unix_micros().to_string())
            .unwrap();
        let delivery = messages(&mut reader, 1, cursor).await;
        assert_eq!(delivery[0].0, cursor + 1);
        latency.push(delivery[0].1);
        assert!(matches!(
            response(&mut writer, id).await,
            Payload::TextAccepted(_)
        ));
    }
    latency.sort_unstable();
    println!(
        "text single delivery: 32 messages, p50_us={}, p95_us={}, max_us={}",
        latency[15], latency[30], latency[31]
    );
    proxy_task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn text_repeated_bursts_with_concurrent_readers() {
    let run = Run::new().await;
    let url = endpoint(run.address);
    let mut clients = Vec::new();
    for token in [&run.owner, &run.member]
        .into_iter()
        .chain(std::iter::repeat_n(&run.reader, 6))
    {
        let mut client = Client::start(&url, token).unwrap();
        connected(&mut client, run.room).await;
        clients.push(client);
    }
    presence(&mut clients[0], 3).await;
    let mut latency = Vec::new();
    let mut interval = time::interval(Duration::from_millis(600));
    interval.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
    for round in 0..10 {
        interval.tick().await;
        for writer in &clients[..2] {
            for _ in 0..12 {
                writer
                    .create(run.room, Uuid::new_v4(), unix_micros().to_string())
                    .unwrap();
            }
        }
        let cursor = round * 24;
        let deliveries = futures_util::future::join_all(
            clients
                .iter_mut()
                .map(|client| messages(client, 24, cursor)),
        )
        .await;
        for delivery in deliveries {
            for (index, (sequence, elapsed)) in delivery.into_iter().enumerate() {
                assert_eq!(sequence, cursor + index as u64 + 1);
                latency.push(elapsed);
            }
        }
    }
    latency.sort_unstable();
    let percentile = |percent: usize| latency[(latency.len() * percent).div_ceil(100) - 1];
    println!(
        "text repeated bursts: {} deliveries, p50_us={}, p95_us={}, p99_us={}, max_us={}",
        latency.len(),
        percentile(50),
        percentile(95),
        percentile(99),
        percentile(100)
    );
}

fn raw_request(
    address: SocketAddr,
    token: &str,
) -> tokio_tungstenite::tungstenite::handshake::client::Request {
    let mut request = endpoint(address).into_client_request().unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    request
}

async fn raw_send<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    version: u32,
    payload: Payload,
) {
    let message = Envelope {
        protocol_major: version,
        message_id: Uuid::new_v4().to_string(),
        cursor: None,
        payload: Some(payload),
    };
    socket
        .send(Message::Binary(message.encode_to_vec().into()))
        .await
        .unwrap();
}

async fn raw_receive<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
) -> Envelope {
    let Message::Binary(bytes) = time::timeout(TIMEOUT, socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
    else {
        panic!("expected binary frame")
    };
    Envelope::decode(bytes).unwrap()
}

fn hello(supported_protocol_majors: Vec<u32>) -> Payload {
    Payload::ClientHello(ClientHello {
        supported_protocol_majors,
    })
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn realtime_wire_bounds_and_slow_reader_isolation() {
    let run = Run::new().await;
    let unauthenticated = connect_async(endpoint(run.address)).await;
    assert!(matches!(unauthenticated, Err(Error::Http(response)) if response.status() == 401));

    let mut sockets: Vec<WebSocketStream<MaybeTlsStream<TcpStream>>> = Vec::new();
    for _ in 0..8 {
        let (mut socket, _) = connect_async(raw_request(run.address, &run.owner))
            .await
            .unwrap();
        raw_send(&mut socket, 99, hello(vec![99, 1])).await;
        assert!(
            matches!(raw_receive(&mut socket).await.payload, Some(Payload::ServerHello(hello)) if hello.selected_protocol_major == 1)
        );
        sockets.push(socket);
    }
    assert!(
        matches!(connect_async(raw_request(run.address, &run.owner)).await, Err(Error::Http(response)) if response.status() == 429)
    );
    drop(sockets);

    let (mut invalid, _) = connect_async(raw_request(run.address, &run.member))
        .await
        .unwrap();
    raw_send(&mut invalid, 99, hello(vec![99])).await;
    assert!(
        matches!(raw_receive(&mut invalid).await.payload, Some(Payload::RealtimeError(error)) if error.fatal && error.code == "unsupported_protocol")
    );
    let (mut malformed, _) = connect_async(raw_request(run.address, &run.member))
        .await
        .unwrap();
    raw_send(&mut malformed, 1, hello(vec![1])).await;
    raw_receive(&mut malformed).await;
    malformed
        .send(Message::Binary(vec![0xff].into()))
        .await
        .unwrap();
    assert!(
        matches!(raw_receive(&mut malformed).await.payload, Some(Payload::RealtimeError(error)) if error.fatal && error.code == "malformed_envelope")
    );
    let (mut oversized, _) = connect_async(raw_request(run.address, &run.member))
        .await
        .unwrap();
    raw_send(&mut oversized, 1, hello(vec![1])).await;
    raw_receive(&mut oversized).await;
    oversized
        .send(Message::Binary(vec![0; MAX_REALTIME_BYTES + 1].into()))
        .await
        .unwrap();
    let reply = time::timeout(TIMEOUT, oversized.next()).await.unwrap();
    assert!(!matches!(reply, Some(Ok(Message::Binary(_)))));
    wait_count(&run, 0).await;

    let user: Uuid = sqlx::query_scalar("SELECT user_id FROM relay.sessions WHERE token_hash = $1")
        .bind(
            crate::credentials::token_hash(&run.owner)
                .unwrap()
                .as_slice(),
        )
        .fetch_one(&run.fixture.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO relay.text_messages (channel_id, sequence, author_id, client_message_id, body)
         SELECT $1, n, $2, gen_random_uuid(), repeat('x', 4096) FROM generate_series(1, 5000) n",
    )
    .bind(run.room)
    .bind(user)
    .execute(&run.fixture.pool)
    .await
    .unwrap();
    let tcp = TcpSocket::new_v4().unwrap();
    tcp.set_recv_buffer_size(4096).unwrap();
    let stream = tcp.connect(run.address).await.unwrap();
    let (mut slow, _) = client_async(raw_request(run.address, &run.owner), stream)
        .await
        .unwrap();
    raw_send(&mut slow, 1, hello(vec![1])).await;
    raw_receive(&mut slow).await;
    raw_send(
        &mut slow,
        PROTOCOL_MAJOR,
        Payload::SubscribeText(SubscribeText {
            channel_id: run.room.to_string(),
            after: Some(0),
        }),
    )
    .await;
    raw_receive(&mut slow).await;
    // Stop draining the socket during its replay while an independent client queries the same channel.
    let mut healthy = Client::start(&endpoint(run.address), &run.member).unwrap();
    let history = healthy.history(run.room, None, 12).unwrap();
    assert!(
        matches!(response(&mut healthy, history).await, Payload::TextHistory(page) if page.messages.len() == 12)
    );
    wait_count(&run, 1).await;
    let write = healthy
        .create(
            run.room,
            Uuid::new_v4(),
            "healthy client still works".into(),
        )
        .unwrap();
    assert!(
        matches!(response(&mut healthy, write).await, Payload::TextAccepted(ack) if ack.message.as_ref().is_some_and(|message| message.sequence == 5001))
    );
}

async fn wait_count(run: &Run, expected: usize) {
    time::timeout(TIMEOUT, async {
        while run.fixture.realtime.connection_count() != expected {
            time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("socket permits did not recover");
}
