mod discovery;
mod group_voice;
mod pictures;
mod realtime;

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

use crate::{api, credentials, database, health, invitations, voice};

const PASSWORD: &str = "correct horse backend test";
const NEXT_PASSWORD: &str = "another correct backend password";

struct Fixture {
    pool: PgPool,
    public: Router,
    internal: Router,
    node: String,
    realtime: std::sync::Arc<crate::realtime::Hub>,
}

impl Fixture {
    async fn new() -> Self {
        let pool = database::connect(&std::env::var("RELAY_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let (node, key) = credentials::new_token().unwrap();
        let app = api::App::new(pool.clone(), Some(key)).await.unwrap();
        let realtime = app.realtime.clone();
        Self {
            public: health::router(pool.clone()).merge(api::public(app.clone())),
            internal: voice::internal(app),
            pool,
            node,
            realtime,
        }
    }

    async fn site_invite(&self) -> Value {
        let mut connection = self.pool.acquire().await.unwrap();
        serde_json::to_value(
            invitations::issue(&mut connection, None, None)
                .await
                .unwrap(),
        )
        .unwrap()
    }

    async fn register(&self, name: &str, invite: &str, expected: u16) -> Value {
        self.api(
            "POST",
            "/auth/register",
            None,
            json!({
                "username": name, "password": PASSWORD, "invitation": invite,
            }),
            expected,
        )
        .await
    }

    async fn api(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Value,
        expected: u16,
    ) -> Value {
        let (status, body) =
            request(&self.public, method, &format!("/api/v1{path}"), token, body).await;
        assert_eq!(status.as_u16(), expected, "{method} {path}");
        body
    }

    async fn authorize(&self, token: &str, room: &str, expected: u16) -> Value {
        let (status, body) = request(
            &self.internal,
            "POST",
            "/internal/v1/voice/authorize",
            Some(&self.node),
            json!({"token": token, "room_id": room}),
        )
        .await;
        assert_eq!(status.as_u16(), expected);
        body
    }
}

async fn request(
    router: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    payload: Value,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = if payload.is_null() {
        request.body(Body::empty())
    } else {
        request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(payload.to_string()))
    }
    .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store"
    );
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body)
}

fn value<'a>(json: &'a Value, field: &str) -> &'a str {
    json[field].as_str().unwrap()
}

fn username() -> String {
    format!(
        "test_{}",
        credentials::new_token().unwrap().1[..8]
            .iter()
            .map(|value| format!("{value:02x}"))
            .collect::<String>()
    )
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn backend_postgres_identity_and_invitation_lifecycle() {
    let fixture = Fixture::new().await;
    let owner = username();
    let valid = fixture.site_invite().await;
    fixture
        .api(
            "POST",
            "/auth/register",
            None,
            json!({"username":owner,"password":"x".repeat(8192),"invitation":valid["token"]}),
            413,
        )
        .await;
    fixture.register("!", value(&valid, "token"), 400).await;
    fixture.register(&owner, "invalid", 400).await;

    let invite = value(&valid, "token");
    let other = username();
    let register = |name: String| {
        let body = json!({"username": name, "password": PASSWORD, "invitation": invite});
        async { request(&fixture.public, "POST", "/api/v1/auth/register", None, body).await }
    };
    let ((first, one), (second, two)) =
        tokio::join!(register(owner.clone()), register(other.clone()));
    let (account, registered, rejected) = if first == StatusCode::CREATED {
        assert_eq!(second, StatusCode::BAD_REQUEST);
        (one, owner, other)
    } else {
        assert_eq!(second, StatusCode::CREATED);
        assert_eq!(first, StatusCode::BAD_REQUEST);
        (two, other, owner)
    };

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM relay.users WHERE username = $1")
        .bind(rejected)
        .fetch_one(&fixture.pool)
        .await
        .unwrap();
    assert_eq!(count, 0, "losing registration rolls back its user");
    assert_eq!(
        fixture.register(&username(), invite, 400).await["error"],
        "invalid_invitation"
    );

    let expired = fixture.site_invite().await;
    sqlx::query(
        "UPDATE relay.invitations SET created_at = now() - interval '2 days', expires_at = now() - interval '1 day'
         WHERE id = $1::uuid",
    ).bind(value(&expired, "id")).execute(&fixture.pool).await.unwrap();
    fixture
        .register(&username(), value(&expired, "token"), 400)
        .await;

    let current = Some(value(&account, "token"));
    assert_eq!(
        fixture.api("GET", "/me", current, Value::Null, 200).await["username"],
        registered
    );
    for name in [&registered, &username()] {
        assert_eq!(
            fixture
                .api(
                    "POST",
                    "/auth/login",
                    None,
                    json!({"username":name,"password":"invalid"}),
                    401
                )
                .await["error"],
            "unauthorized"
        );
    }
    let login = fixture
        .api(
            "POST",
            "/auth/login",
            None,
            json!({"username":registered.to_uppercase(), "password":PASSWORD}),
            200,
        )
        .await;
    let secondary = Some(value(&login, "token"));
    let id = value(&login["session"], "id");
    let sessions = fixture
        .api("GET", "/sessions", current, Value::Null, 200)
        .await;
    assert_eq!(sessions["sessions"].as_array().unwrap().len(), 2);

    let foreign = fixture.site_invite().await;
    let outsider = fixture
        .register(&username(), value(&foreign, "token"), 201)
        .await;
    fixture
        .api(
            "DELETE",
            &format!("/sessions/{id}"),
            Some(value(&outsider, "token")),
            Value::Null,
            404,
        )
        .await;
    fixture
        .api(
            "DELETE",
            &format!("/sessions/{id}"),
            current,
            Value::Null,
            204,
        )
        .await;
    fixture.api("GET", "/me", secondary, Value::Null, 401).await;

    let login = fixture
        .api(
            "POST",
            "/auth/login",
            None,
            json!({"username":registered,"password":PASSWORD}),
            200,
        )
        .await;
    sqlx::query(
        "UPDATE relay.sessions SET created_at = now() - interval '2 days', expires_at = now() - interval '1 day'
         WHERE id = $1::uuid",
    ).bind(value(&login["session"], "id")).execute(&fixture.pool).await.unwrap();
    fixture
        .api("GET", "/me", Some(value(&login, "token")), Value::Null, 401)
        .await;

    let peer = fixture
        .api(
            "POST",
            "/auth/login",
            None,
            json!({"username":registered,"password":PASSWORD}),
            200,
        )
        .await;
    fixture
        .api(
            "PUT",
            "/auth/password",
            current,
            json!({"current_password":"wrong", "new_password":NEXT_PASSWORD}),
            401,
        )
        .await;
    fixture
        .api(
            "PUT",
            "/auth/password",
            current,
            json!({"current_password":PASSWORD, "new_password":NEXT_PASSWORD}),
            204,
        )
        .await;
    fixture.api("GET", "/me", current, Value::Null, 401).await;
    fixture
        .api("GET", "/me", Some(value(&peer, "token")), Value::Null, 401)
        .await;
    fixture
        .api(
            "POST",
            "/auth/login",
            None,
            json!({"username":registered,"password":PASSWORD}),
            401,
        )
        .await;
    let login = fixture
        .api(
            "POST",
            "/auth/login",
            None,
            json!({"username":registered,"password":NEXT_PASSWORD}),
            200,
        )
        .await;
    let replacement = Some(value(&login, "token"));
    fixture
        .api("DELETE", "/sessions/current", replacement, Value::Null, 204)
        .await;
    fixture
        .api("GET", "/me", replacement, Value::Null, 401)
        .await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn backend_postgres_communities_channels_and_voice_authorization() {
    let fixture = Fixture::new().await;
    let site = fixture.site_invite().await;
    let owner = fixture
        .register(&username(), value(&site, "token"), 201)
        .await;
    let owner_token = Some(value(&owner, "token"));
    let community = fixture
        .api(
            "POST",
            "/communities",
            owner_token,
            json!({"name":"Friends"}),
            201,
        )
        .await;
    assert_eq!(community["role"], "owner");
    let root = format!("/communities/{}", value(&community, "id"));
    let invites = format!("{root}/invitations");
    let channels = format!("{root}/channels");

    let mut admin = fixture.pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM relay.communities WHERE id = $1 FOR NO KEY UPDATE")
        .bind(value(&community, "id").parse::<uuid::Uuid>().unwrap())
        .execute(&mut *admin)
        .await
        .unwrap();
    let members = format!("{root}/members");
    let (roster, rooms) = tokio::join!(
        fixture.api("GET", &members, owner_token, Value::Null, 200),
        fixture.api("GET", &channels, owner_token, Value::Null, 200),
    );
    assert_eq!(roster["items"].as_array().unwrap().len(), 1);
    assert_eq!(rooms["items"], json!([]));
    admin.rollback().await.unwrap();

    let revoked = fixture
        .api("POST", &invites, owner_token, Value::Null, 201)
        .await;
    fixture
        .api(
            "DELETE",
            &format!("{invites}/{}", value(&revoked, "id")),
            owner_token,
            Value::Null,
            204,
        )
        .await;
    fixture
        .register(&username(), value(&revoked, "token"), 400)
        .await;
    let invitation = fixture
        .api("POST", &invites, owner_token, Value::Null, 201)
        .await;
    let member = fixture
        .register(&username(), value(&invitation, "token"), 201)
        .await;
    let member_token = Some(value(&member, "token"));
    let member_id = value(&member["user"], "id");
    let member_path = format!("{root}/members/{member_id}");
    assert_eq!(
        fixture
            .api("GET", &root, member_token, Value::Null, 200)
            .await["role"],
        "member"
    );
    let list = fixture
        .api("GET", &invites, owner_token, Value::Null, 200)
        .await;
    let items = list["items"].as_array().unwrap();
    assert!(items.iter().all(|item| item.get("token").is_none()));
    assert!(items.iter().any(|item| item["status"] == "redeemed"));
    assert!(items.iter().any(|item| item["status"] == "revoked"));
    fixture
        .api("POST", &invites, member_token, Value::Null, 403)
        .await;
    fixture
        .api(
            "PUT",
            &member_path,
            member_token,
            json!({"role":"admin"}),
            403,
        )
        .await;
    fixture
        .api(
            "PUT",
            &member_path,
            owner_token,
            json!({"role":"owner"}),
            403,
        )
        .await;
    fixture
        .api(
            "DELETE",
            &format!("{root}/members/{}", value(&owner["user"], "id")),
            owner_token,
            Value::Null,
            403,
        )
        .await;

    let site = fixture.site_invite().await;
    let outsider = fixture
        .register(&username(), value(&site, "token"), 201)
        .await;
    let outsider_token = Some(value(&outsider, "token"));
    let separate = fixture
        .api(
            "POST",
            "/communities",
            outsider_token,
            json!({"name":"Other group"}),
            201,
        )
        .await;
    let other = format!("/communities/{}", value(&separate, "id"));
    fixture
        .api("GET", &root, outsider_token, Value::Null, 404)
        .await;
    fixture
        .api(
            "GET",
            &format!("{root}/members"),
            outsider_token,
            Value::Null,
            404,
        )
        .await;
    fixture.api("GET", &root, None, Value::Null, 401).await;
    fixture
        .api("GET", "/communities/bad-id", owner_token, Value::Null, 400)
        .await;
    assert_eq!(
        fixture
            .api("GET", "/communities", outsider_token, Value::Null, 200)
            .await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let admin_room = fixture
        .api(
            "POST",
            &channels,
            owner_token,
            json!({"name":"Staff", "kind":"voice", "minimum_role":"admin"}),
            201,
        )
        .await;
    let lobby = fixture
        .api(
            "POST",
            &channels,
            owner_token,
            json!({"name":"Lobby", "kind":"voice", "minimum_role":"member"}),
            201,
        )
        .await;
    let text = fixture
        .api(
            "POST",
            &channels,
            owner_token,
            json!({"name":"Chat", "kind":"text", "minimum_role":"member"}),
            201,
        )
        .await;
    let channel_id = value(&admin_room, "id");
    let lobby_id = value(&lobby, "id");
    let restricted = format!("{channels}/{channel_id}");
    let grant = format!("{restricted}/voice-grants");
    let lobby_grant = format!("{channels}/{lobby_id}/voice-grants");
    fixture
        .api(
            "GET",
            &format!("{other}/channels/{lobby_id}"),
            outsider_token,
            Value::Null,
            404,
        )
        .await;
    assert_eq!(
        fixture
            .api("GET", &channels, member_token, Value::Null, 200)
            .await["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    fixture
        .api("GET", &restricted, member_token, Value::Null, 404)
        .await;
    fixture
        .api("POST", &grant, member_token, Value::Null, 404)
        .await;
    fixture
        .api("POST", &lobby_grant, outsider_token, Value::Null, 404)
        .await;
    fixture
        .api(
            "POST",
            &format!("{channels}/{}/voice-grants", value(&text, "id")),
            owner_token,
            Value::Null,
            404,
        )
        .await;
    fixture
        .api(
            "PUT",
            &member_path,
            owner_token,
            json!({"role":"admin"}),
            204,
        )
        .await;
    fixture
        .api(
            "POST",
            &channels,
            member_token,
            json!({"name":"Private","kind":"voice","minimum_role":"owner"}),
            403,
        )
        .await;

    let credential = fixture
        .api("POST", &grant, member_token, Value::Null, 201)
        .await;
    let token = value(&credential, "token");
    let authorized = fixture.authorize(token, channel_id, 200).await;
    assert_eq!(authorized["user_id"], member_id);
    assert_eq!(authorized["session_id"], member["session"]["id"]);
    assert_eq!(authorized["room_id"], channel_id);
    fixture.authorize(token, lobby_id, 401).await;
    let (public_status, _) = request(
        &fixture.public,
        "POST",
        "/internal/v1/voice/authorize",
        Some(&fixture.node),
        json!({"token":token,"room_id":channel_id}),
    )
    .await;
    assert_eq!(public_status, StatusCode::NOT_FOUND);
    let (internal_status, _) = request(
        &fixture.internal,
        "POST",
        "/internal/v1/voice/authorize",
        member_token,
        json!({"token":token,"room_id":channel_id}),
    )
    .await;
    assert_eq!(internal_status, StatusCode::UNAUTHORIZED);

    let manager_invite = fixture
        .api("POST", &invites, member_token, Value::Null, 201)
        .await;
    fixture
        .api(
            "PUT",
            &member_path,
            owner_token,
            json!({"role":"member"}),
            204,
        )
        .await;
    fixture.authorize(token, channel_id, 401).await;
    fixture
        .api(
            "POST",
            "/invitations/redeem",
            outsider_token,
            json!({"token":manager_invite["token"]}),
            400,
        )
        .await;
    let lobby_access = fixture
        .api("POST", &lobby_grant, member_token, Value::Null, 201)
        .await;
    let lobby_token = value(&lobby_access, "token");
    fixture.authorize(lobby_token, lobby_id, 200).await;
    fixture
        .api(
            "PUT",
            &format!("{channels}/{lobby_id}"),
            owner_token,
            json!({"name":"Lobby","minimum_role":"admin"}),
            200,
        )
        .await;
    fixture.authorize(lobby_token, lobby_id, 401).await;
    fixture
        .api(
            "PUT",
            &format!("{channels}/{lobby_id}"),
            owner_token,
            json!({"name":"Lobby","minimum_role":"member"}),
            200,
        )
        .await;
    fixture.authorize(lobby_token, lobby_id, 401).await;
    let lobby_access = fixture
        .api("POST", &lobby_grant, member_token, Value::Null, 201)
        .await;
    fixture
        .api("DELETE", &member_path, owner_token, Value::Null, 204)
        .await;
    fixture
        .authorize(value(&lobby_access, "token"), lobby_id, 401)
        .await;
    fixture
        .api("GET", &root, member_token, Value::Null, 404)
        .await;

    let fresh = fixture
        .api("POST", &invites, owner_token, Value::Null, 201)
        .await;
    fixture
        .api(
            "POST",
            "/invitations/redeem",
            outsider_token,
            json!({"token":fresh["token"]}),
            200,
        )
        .await;
    fixture
        .api(
            "POST",
            "/invitations/redeem",
            member_token,
            json!({"token":fresh["token"]}),
            400,
        )
        .await;
    let credential = fixture
        .api("POST", &lobby_grant, outsider_token, Value::Null, 201)
        .await;
    fixture
        .api(
            "DELETE",
            "/sessions/current",
            outsider_token,
            Value::Null,
            204,
        )
        .await;
    fixture
        .authorize(value(&credential, "token"), lobby_id, 401)
        .await;

    let expiring = fixture
        .api("POST", &lobby_grant, owner_token, Value::Null, 201)
        .await;
    let token = value(&expiring, "token");
    sqlx::query("UPDATE relay.voice_grants SET expires_at = now() WHERE token_hash = $1")
        .bind(credentials::token_hash(token).unwrap().as_slice())
        .execute(&fixture.pool)
        .await
        .unwrap();
    fixture.authorize(token, lobby_id, 401).await;
    fixture
        .api(
            "DELETE",
            &format!("{channels}/{lobby_id}"),
            owner_token,
            Value::Null,
            204,
        )
        .await;
    fixture
        .api(
            "GET",
            &format!("{channels}/{lobby_id}"),
            owner_token,
            Value::Null,
            404,
        )
        .await;
}
