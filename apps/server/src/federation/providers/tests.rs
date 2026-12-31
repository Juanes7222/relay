use std::sync::{Arc, LazyLock};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, Response, header},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tower::ServiceExt;

use super::*;

#[test]
fn configured_federation_requires_an_enabled_provider() {
    let input = br#"[{"id":"steam","kind":"steam","enabled":false}]"#;
    assert!(load("https://relay.example", input.as_slice()).is_err());
}

#[test]
fn provider_file_must_fit_the_configuration_limit() {
    let oversized = vec![b' '; MAX_CONFIG_BYTES + 1];
    assert!(load("https://relay.example", oversized.as_slice()).is_err());
}
use crate::{api, credentials::new_token, database, invitations};

const SITE: &str = "http://127.0.0.1:8080";
const OIDC: &str = "https://identity.example/tenant";

static SIGNER: LazyLock<EcdsaKeyPair> = LazyLock::new(|| {
    let random = SystemRandom::new();
    let document = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random).unwrap();
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, document.as_ref(), &random).unwrap()
});

fn signed_token(payload: Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"ES256","kid":"test-key","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).unwrap());
    let message = format!("{header}.{payload}");
    let signature = SIGNER
        .sign(&SystemRandom::new(), message.as_bytes())
        .unwrap();
    format!("{message}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
}

fn parameters(text: &[u8]) -> BTreeMap<String, String> {
    serde_urlencoded::from_bytes(text).unwrap()
}

fn provider_response(body: Value) -> HttpResponse {
    Response::builder()
        .header(header::CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(&body).unwrap())
        .unwrap()
}

fn simulated_provider(request: HttpRequest, origin: &Url) -> Result<HttpResponse, Failure> {
    let host = request.uri().host().unwrap();
    let path = request.uri().path();
    let issuer = if host == "accounts.google.com" {
        GOOGLE
    } else {
        OIDC
    };
    let response = match (host, path) {
        ("discord.com", "/api/oauth2/token") => {
            let form = parameters(request.body());
            let (subject, challenge) = form["code"].split_once('.').unwrap();
            assert!(
                request.headers()[header::AUTHORIZATION]
                    .to_str()
                    .unwrap()
                    .starts_with("Basic ")
            );
            assert_eq!(form["grant_type"], "authorization_code");
            assert_eq!(
                form["redirect_uri"],
                origin
                    .join("/api/v1/auth/federation/callback/discord")
                    .unwrap()
                    .as_str()
            );
            assert_eq!(challenge, challenge_for(&form["code_verifier"]));
            provider_response(
                json!({"access_token":subject, "token_type":"Bearer","scope":"identify",
                "refresh_token":"discard-this-discord-refresh-token"}),
            )
        }
        ("discord.com", "/api/v10/users/@me") => {
            let subject = request.headers()[header::AUTHORIZATION]
                .to_str()
                .unwrap()
                .strip_prefix("Bearer ")
                .unwrap();
            provider_response(
                json!({"id":subject,"global_name":"Discord person","email":"same@example.net",
                "avatar":"123456789012345678901234567890ab"}),
            )
        }
        ("steamcommunity.com", "/openid/login") => {
            let form = parameters(request.body());
            assert_eq!(form["openid.mode"], "check_authentication");
            assert_eq!(
                form["openid.op_endpoint"],
                "https://steamcommunity.com/openid/login"
            );
            assert!(!form.contains_key("state"));
            let valid = form["openid.sig"] == "valid";
            Response::builder()
                .body(
                    format!("ns:http://specs.openid.net/auth/2.0\nis_valid:{valid}\n").into_bytes(),
                )
                .unwrap()
        }
        ("offline.example", _) => return Err(Failure::Unavailable),
        (_, path) if path.ends_with("/.well-known/openid-configuration") => {
            provider_response(json!({
                "issuer":issuer, "authorization_endpoint":format!("{issuer}/authorize"),
                "token_endpoint":format!("{issuer}/token"),"jwks_uri":format!("{issuer}/keys"),
                "response_types_supported":["code"],"subject_types_supported":["public"],
                "id_token_signing_alg_values_supported":["ES256"], "code_challenge_methods_supported":["S256"]
            }))
        }
        (_, path) if path.ends_with("/keys") => {
            let key = SIGNER.public_key().as_ref();
            provider_response(
                json!({"keys":[{"kty":"EC","crv":"P-256","kid":"test-key","use":"sig","alg":"ES256",
                "x":URL_SAFE_NO_PAD.encode(&key[1..33]),"y":URL_SAFE_NO_PAD.encode(&key[33..65])}]}),
            )
        }
        (_, path) if path.ends_with("/token") => {
            let form = parameters(request.body());
            let fields: Vec<_> = form["code"].split('.').collect();
            let [subject, challenge, nonce, mode] = fields.as_slice() else {
                panic!("invalid test token request");
            };
            assert_eq!(*challenge, challenge_for(&form["code_verifier"]));
            let now = OffsetDateTime::now_utc().unix_timestamp();
            let mut payload = json!({
                "iss": if *mode == "issuer" { "https://other.example" } else { issuer },
                "sub":subject,
                "aud": if *mode == "audience" { "other-client" } else { "relay-test" },
                "iat":now - 1, "exp": if *mode == "expiry" { now - 1 } else { now + 60 },
                "nonce": if *mode == "nonce" { "wrong-nonce" } else { nonce },
                "name":"External display name", "picture":"https://example.net/avatar", "email":"same@example.net"
            });
            if *mode == "multiple-audiences" {
                payload["aud"] = json!(["relay-test", "other-client"]);
            }
            if *mode == "authorized-party" {
                payload["azp"] = json!("other-client");
            }
            if *mode == "access-token-hash" {
                payload["at_hash"] = json!("wrong-access-token-hash");
            }
            let token = signed_token(payload);
            provider_response(
                json!({"access_token":"unused", "token_type":"Bearer", "id_token":token}),
            )
        }
        _ => panic!("unexpected simulated provider request"),
    };
    Ok(response)
}

fn challenge_for(verifier: &str) -> String {
    PkceCodeChallenge::from_code_verifier_sha256(&PkceCodeVerifier::new(verifier.into()))
        .as_str()
        .into()
}

fn federation() -> Federation {
    let credentials = || Credentials {
        id: ClientId::new("relay-test".into()),
        secret: Some(ClientSecret::new("server-only-test-secret".into())),
    };
    let oidc = |issuer: &str| Protocol::Oidc {
        issuer: issuer.to_owned(),
        credentials: credentials(),
        auth: AuthType::RequestBody,
    };
    let protocols = [
        ("discord", Protocol::Discord(credentials())),
        ("google", oidc(GOOGLE)),
        ("steam", Protocol::Steam),
        ("local", oidc(OIDC)),
        ("offline", oidc("https://offline.example")),
    ];
    let mut federation = Federation::new(
        Url::parse(SITE).unwrap(),
        protocols
            .into_iter()
            .map(|(id, protocol)| {
                (
                    id.into(),
                    Provider {
                        label: id.into(),
                        protocol,
                    },
                )
            })
            .collect(),
    )
    .unwrap();
    federation.simulated = Some(simulated_provider);
    federation
}

#[tokio::test]
async fn oidc_rejects_wrong_nonce_issuer_audience_and_expiry() {
    let config = federation();
    let provider = &config.providers["local"];
    let (verifier, _) = new_token().unwrap();
    let (nonce, _) = new_token().unwrap();
    let challenge = challenge_for(&verifier);
    for mode in [
        "nonce",
        "issuer",
        "audience",
        "expiry",
        "multiple-audiences",
        "authorized-party",
        "access-token-hash",
        "valid",
    ] {
        let query = format!("code=unrelated-subject.{challenge}.{nonce}.{mode}");
        let response = config
            .verify(
                provider,
                Exchange {
                    callback: Url::parse(SITE).unwrap(),
                    state: "state",
                    pkce: &verifier,
                    nonce: &nonce,
                    profile: false,
                },
                &query,
            )
            .await;
        if mode == "valid" {
            let verified = response.unwrap();
            assert_eq!(verified.subject, "unrelated-subject");
            assert!(verified.name.is_none());
        } else {
            assert!(matches!(response, Err(Failure::Invalid)), "{mode}");
        }
    }
}

#[test]
fn config_rejects_remote_plaintext_and_credentialed_origins() {
    assert!(public_origin(SITE).is_some());
    for url in [
        "http://relay.example",
        "https://relay.example/subpath",
        "https://name@relay.example",
        "https://relay.example/?query",
    ] {
        assert!(public_origin(url).is_none(), "{url}");
    }
    let malformed = serde_json::from_value::<Entry>(json!({
        "id":"local", "kind":"oidc","issuer":"http://identity.example","client_id":"relay-test"
    }))
    .unwrap();
    assert!(malformed.build().is_none());
}

struct Fixture {
    app: Router,
    media: Router,
    node: String,
    pool: sqlx::PgPool,
}

impl Fixture {
    async fn new() -> Self {
        Self::on_origin(Url::parse(SITE).unwrap()).await
    }

    async fn on_origin(origin: Url) -> Self {
        Self::with_registration(origin, false).await
    }

    async fn with_registration(origin: Url, open: bool) -> Self {
        let pool = database::connect(&env::var("RELAY_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let (node, key) = new_token().unwrap();
        let mut app = api::App::new(pool.clone(), Some(key)).await.unwrap();
        let mut federation = federation();
        federation.origin = origin;
        app.federation = Some(Arc::new(federation));
        app.open_federated_registration = open;
        Self {
            pool,
            media: crate::voice::internal(app.clone()),
            node,
            app: api::public(app),
        }
    }

    async fn invite(&self) -> String {
        let mut connection = self.pool.acquire().await.unwrap();
        let invitation = invitations::issue(&mut connection, None, None)
            .await
            .unwrap();
        serde_json::to_value(invitation).unwrap()["token"]
            .as_str()
            .unwrap()
            .into()
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let uri = format!("/api/v1/{path}");
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(token) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let request = if body.is_null() {
            builder.body(Body::empty())
        } else {
            builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
        }
        .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let status = response.status();
        let body = to_bytes(response.into_body(), 32768).await.unwrap();
        (
            status,
            if body.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&body).unwrap()
            },
        )
    }

    async fn api(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Value,
        status: u16,
    ) -> Value {
        let (actual, value) = self.request(method, path, token, body).await;
        assert_eq!(actual.as_u16(), status, "{method} {path} {value}");
        value
    }

    async fn start(&self, token: Option<&str>, body: Value) -> Attempt {
        let path = if token.is_some() {
            "me/federation"
        } else {
            "auth/federation"
        };
        let started = self.api("POST", path, token, body, 201).await;
        let browser = Url::parse(str_field(&started, "browser_url")).unwrap();
        assert!(browser.query().is_none());
        let pairing = if let Some(fragment) = browser.fragment() {
            assert!(started.get("pairing_code").is_none());
            fragment.into()
        } else {
            str_field(&started, "pairing_code").into()
        };
        Attempt {
            id: str_field(&started, "id").into(),
            browser,
            proof: str_field(&started, "proof").into(),
            pairing,
        }
    }

    async fn pair(&self, attempt: &Attempt) -> (Url, String) {
        let body = serde_urlencoded::to_string([("code", &attempt.pairing)]).unwrap();
        let request = Request::post(attempt.browser.path())
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), 303);
        assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
        let url = Url::parse(response.headers()[header::LOCATION].to_str().unwrap()).unwrap();
        let cookie = response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        assert!(!url.as_str().contains(&attempt.proof));
        (url, cookie)
    }

    async fn callback_response(&self, url: &Url, cookie: Option<&str>) -> axum::response::Response {
        let mut request = Request::get(&url[url::Position::BeforePath..]);
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        if response.status() == StatusCode::SEE_OTHER {
            assert!(
                response.headers()[header::SET_COOKIE]
                    .to_str()
                    .unwrap()
                    .contains("Max-Age=0")
            );
        }
        response
    }

    async fn callback(&self, url: &Url, cookie: Option<&str>) -> StatusCode {
        self.callback_response(url, cookie).await.status()
    }

    async fn provider_callback(
        &self,
        attempt: &Attempt,
        subject: &str,
        provider: &str,
        mode: &str,
    ) -> (Url, String) {
        let (authorization, cookie) = self.pair(attempt).await;
        let params: BTreeMap<_, _> = authorization.query_pairs().into_owned().collect();
        let callback = if provider == "steam" {
            let mut url = Url::parse(&params["openid.return_to"]).unwrap();
            let claimed = format!("https://steamcommunity.com/openid/id/{subject}");
            let timestamp = OffsetDateTime::now_utc()
                .replace_nanosecond(0)
                .unwrap()
                .format(&Rfc3339)
                .unwrap();
            let nonce = format!("{timestamp}{}-{mode}", attempt.id);
            url.query_pairs_mut().extend_pairs([
                ("openid.ns", "http://specs.openid.net/auth/2.0"),
                ("openid.mode", "id_res"),
                ("openid.return_to", &params["openid.return_to"]),
                (
                    "openid.op_endpoint",
                    "https://steamcommunity.com/openid/login",
                ),
                ("openid.identity", &claimed),
                ("openid.claimed_id", &claimed),
                (
                    "openid.signed",
                    "op_endpoint,claimed_id,identity,return_to,response_nonce,assoc_handle",
                ),
                ("openid.assoc_handle", "test"),
                ("openid.sig", mode),
                ("openid.response_nonce", &nonce),
            ]);
            url
        } else {
            assert_eq!(params["code_challenge_method"], "S256");
            let mut url = Url::parse(&params["redirect_uri"]).unwrap();
            let mut code = format!("{subject}.{}", params["code_challenge"]);
            if provider != "discord" {
                code = format!("{code}.{}.{mode}", params["nonce"]);
            }
            url.query_pairs_mut()
                .extend_pairs([("state", &params["state"]), ("code", &code)]);
            if provider == "discord" {
                url.query_pairs_mut().append_pair("iss", DISCORD);
            }
            url
        };
        (callback, cookie)
    }

    async fn proof(&self, attempt: &Attempt, subject: &str, provider: &str, mode: &str) -> Url {
        let (mut callback, cookie) = self
            .provider_callback(attempt, subject, provider, mode)
            .await;
        assert_eq!(self.callback(&callback, None).await, StatusCode::GONE);
        if mode == "malformed" {
            callback.query_pairs_mut().append_pair("state", "duplicate");
            assert_eq!(
                self.callback(&callback, Some(&cookie)).await,
                StatusCode::GONE
            );
        } else {
            assert_eq!(
                self.callback(&callback, Some(&cookie)).await,
                StatusCode::SEE_OTHER
            );
            assert_eq!(
                self.callback(&callback, Some(&cookie)).await,
                StatusCode::GONE
            );
        }
        callback
    }

    async fn complete(&self, attempt: &Attempt, token: Option<&str>) -> (StatusCode, Value) {
        self.request(
            "POST",
            &attempt.path("complete"),
            token,
            json!({"proof":attempt.proof}),
        )
        .await
    }

    async fn flow(
        &self,
        token: Option<&str>,
        request: Value,
        provider: &str,
        subject: &str,
    ) -> (StatusCode, Value) {
        let attempt = self.start(token, request).await;
        assert_eq!(self.complete(&attempt, token).await.1["status"], "pending");
        self.proof(&attempt, subject, provider, "valid").await;
        self.complete(&attempt, token).await
    }

    async fn register(&self, provider: &str, subject: &str) -> Value {
        let (status, result) = self
            .flow(
                None,
                json!({"operation":"register","provider":provider,
            "username":random_username(),"invitation":self.invite().await}),
                provider,
                subject,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{result}");
        result["login"].clone()
    }
}

async fn browser_sign_in(
    fixture: &Fixture,
    provider: &str,
    subject: &str,
    invitation: Option<&str>,
) -> (Attempt, String) {
    let key = uuid::Uuid::new_v4();
    let attempt = fixture
        .start(
            None,
            json!({
                "operation": "continue",
                "provider": provider,
                "invitation": invitation,
                "loopback_port": 49152,
                "loopback_key": key
            }),
        )
        .await;
    let receipt = browser_receipt(fixture, &attempt, provider, subject, key).await;
    (attempt, receipt)
}

async fn browser_receipt(
    fixture: &Fixture,
    attempt: &Attempt,
    provider: &str,
    subject: &str,
    key: uuid::Uuid,
) -> String {
    assert!(attempt.browser.fragment().is_some());
    let entry = fixture
        .app
        .clone()
        .oneshot(
            Request::get(attempt.browser.path())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(entry.status(), StatusCode::OK);
    let entry = to_bytes(entry.into_body(), 16384).await.unwrap();
    let html = std::str::from_utf8(&entry).unwrap();
    assert!(html.contains("browser.js"));
    assert!(!html.contains("Pairing code"));
    let (callback, cookie) = fixture
        .provider_callback(attempt, subject, provider, "valid")
        .await;
    assert_eq!(fixture.callback(&callback, None).await, StatusCode::GONE);
    let response = fixture.callback_response(&callback, Some(&cookie)).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let location = response.headers()[header::LOCATION].to_str().unwrap();
    let prefix = format!("http://127.0.0.1:49152/relay/federation/{key}/");
    let receipt = location.strip_prefix(&prefix).unwrap().to_owned();
    assert_eq!(receipt.len(), 43);
    assert_eq!(
        fixture.callback(&callback, Some(&cookie)).await,
        StatusCode::GONE
    );
    receipt
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn browser_handoff_links_google_and_discord_to_the_initiating_relay_account() {
    use std::num::NonZeroU16;

    use relay_client_sdk::{
        control::{Control, Error},
        federation::{AccountVerification, Completion},
    };

    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    let fixture = Fixture::on_origin(Url::parse(&origin).unwrap()).await;
    let router = fixture.app.clone();
    let server = tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
    let sdk = Control::new(&origin).unwrap();
    let steam_subject = subject();
    let account = fixture.register("steam", &steam_subject).await;
    let token = str_field(&account, "token");
    let (_, other_session) = fixture
        .flow(
            None,
            json!({"operation": "login", "provider": "steam"}),
            "steam",
            &steam_subject,
        )
        .await;
    let other_token = str_field(&other_session["login"], "token");

    for provider in ["google", "discord"] {
        let key = uuid::Uuid::new_v4();
        let attempt = sdk
            .start_browser_account_verification(
                token,
                AccountVerification::Link {
                    provider: provider.into(),
                    sign_in_enabled: true,
                },
                NonZeroU16::new(49152).unwrap(),
                key,
            )
            .await
            .unwrap();
        assert!(attempt.pairing_code.is_empty());
        let browser = Attempt {
            id: attempt.id.to_string(),
            browser: attempt.browser_url.clone(),
            pairing: attempt.browser_url.fragment().unwrap().into(),
            proof: "opaque-sdk-proof".into(),
        };
        let external_subject = subject();
        let receipt = browser_receipt(&fixture, &browser, provider, &external_subject, key).await;
        assert!(matches!(
            sdk.complete_browser_federation(&attempt, Some(token), None)
                .await
                .unwrap(),
            Completion::Pending
        ));
        assert!(matches!(
            sdk.complete_browser_federation(&attempt, Some(other_token), Some(&receipt))
                .await,
            Err(Error::Rejected { code, .. }) if code == "authentication_attempt_ended"
        ));
        assert!(matches!(
            sdk.complete_browser_federation(&attempt, Some(token), Some(&receipt))
                .await
                .unwrap(),
            Completion::Updated
        ));
        assert!(matches!(
            sdk.complete_browser_federation(&attempt, Some(token), Some(&receipt))
                .await,
            Err(Error::Rejected { code, .. }) if code == "authentication_attempt_ended"
        ));
        let (status, signed_in) = fixture
            .flow(
                None,
                json!({"operation": "login", "provider": provider}),
                provider,
                &external_subject,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{signed_in}");
        assert_eq!(signed_in["login"]["user"]["id"], account["user"]["id"]);
    }
    server.abort();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn browser_handoff_registers_and_signs_in_google_discord_and_steam() {
    let fixture = Fixture::with_registration(Url::parse(SITE).unwrap(), true).await;
    for provider in ["google", "discord", "steam"] {
        let subject = subject();
        let (attempt, receipt) = browser_sign_in(&fixture, provider, &subject, None).await;
        assert_eq!(
            fixture.complete(&attempt, None).await.1["status"],
            "pending"
        );
        assert_eq!(
            fixture
                .api(
                    "POST",
                    &attempt.path("complete"),
                    None,
                    json!({"proof": attempt.proof, "receipt": new_token().unwrap().0}),
                    200
                )
                .await["status"],
            "pending"
        );
        let created = fixture
            .api(
                "POST",
                &attempt.path("complete"),
                None,
                json!({"proof": attempt.proof, "receipt": receipt}),
                200,
            )
            .await;
        assert_eq!(created["status"], "signed_in");
        assert!(str_field(&created["login"]["user"], "username").starts_with("relay_"));

        let (attempt, receipt) = browser_sign_in(&fixture, provider, &subject, None).await;
        let signed_in = fixture
            .api(
                "POST",
                &attempt.path("complete"),
                None,
                json!({"proof": attempt.proof, "receipt": receipt}),
                200,
            )
            .await;
        assert_eq!(
            signed_in["login"]["user"]["id"],
            created["login"]["user"]["id"]
        );
        assert_ne!(
            signed_in["login"]["session"]["id"],
            created["login"]["session"]["id"]
        );
    }
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn browser_handoff_respects_invitation_only_registration() {
    let fixture = Fixture::new().await;
    let subject = subject();
    let provider = "steam";
    let (attempt, receipt) = browser_sign_in(&fixture, provider, &subject, None).await;
    let rejected = fixture
        .api(
            "POST",
            &attempt.path("complete"),
            None,
            json!({"proof": attempt.proof, "receipt": receipt}),
            400,
        )
        .await;
    assert_eq!(rejected["error"], "invitation_required");

    let invitation = fixture.invite().await;
    let (attempt, receipt) = browser_sign_in(&fixture, provider, &subject, Some(&invitation)).await;
    let created = fixture
        .api(
            "POST",
            &attempt.path("complete"),
            None,
            json!({"proof": attempt.proof, "receipt": receipt}),
            200,
        )
        .await;
    assert_eq!(created["status"], "signed_in");
    let digest = invitations::digest(&invitation).unwrap();
    assert!(
        !invitations::is_available(&fixture.pool, &digest)
            .await
            .unwrap()
    );

    let (attempt, receipt) = browser_sign_in(&fixture, provider, &subject, None).await;
    let signed_in = fixture
        .api(
            "POST",
            &attempt.path("complete"),
            None,
            json!({"proof": attempt.proof, "receipt": receipt}),
            200,
        )
        .await;
    assert_eq!(
        signed_in["login"]["user"]["id"],
        created["login"]["user"]["id"]
    );
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn open_registration_creates_provider_accounts_without_community_membership() {
    let fixture = Fixture::with_registration(Url::parse(SITE).unwrap(), true).await;
    let providers = fixture
        .api("GET", "auth/providers", None, Value::Null, 200)
        .await;
    assert_eq!(providers["open_federated_registration"], true);

    for provider in ["google", "discord"] {
        let subject = subject();
        let username = random_username();
        let registration = json!({"operation":"register","provider":provider,"username":username});
        let (status, created) = fixture.flow(None, registration, provider, &subject).await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let login = &created["login"];
        assert_eq!(login["user"]["username"], username);
        let token = str_field(login, "token");
        let communities = fixture
            .api("GET", "communities", Some(token), Value::Null, 200)
            .await;
        assert_eq!(communities["items"], json!([]));
        let (status, signed_in) = fixture
            .flow(
                None,
                json!({"operation":"login","provider":provider}),
                provider,
                &subject,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{signed_in}");
        assert_eq!(signed_in["login"]["user"]["id"], login["user"]["id"]);
    }

    let closed = Fixture::new().await;
    let error = closed
        .api(
            "POST",
            "auth/federation",
            None,
            json!({"operation":"register","provider":"google","username":random_username()}),
            400,
        )
        .await;
    assert_eq!(error["error"], "invitation_required");
}

struct Attempt {
    id: String,
    browser: Url,
    proof: String,
    pairing: String,
}

impl Attempt {
    fn path(&self, endpoint: &str) -> String {
        format!("auth/federation/{}/{endpoint}", self.id)
    }
}

fn str_field<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap()
}

fn random_username() -> String {
    format!("test_{}", &uuid::Uuid::new_v4().simple().to_string()[..22])
}

fn subject() -> String {
    let (_, bytes) = new_token().unwrap();
    (u64::from_le_bytes(bytes[..8].try_into().unwrap()) % 89_999_999_999_999_999
        + 10_000_000_000_000_000)
        .to_string()
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn federation_registers_and_links_all_protocols_without_merging_email_or_data() {
    let fixture = Fixture::new().await;
    let google = subject();
    let discord = subject();
    let steam = subject();
    let local = subject();
    let login = fixture.register("google", &google).await;
    let token = str_field(&login, "token");
    let user = &login["user"]["id"];
    let community = fixture
        .api(
            "POST",
            "communities",
            Some(token),
            json!({"name":"Federation test"}),
            201,
        )
        .await;
    for (provider, subject) in [("discord", &discord), ("steam", &steam), ("local", &local)] {
        let result = fixture
            .flow(
                Some(token),
                json!({"operation":"link","provider":provider}),
                provider,
                subject,
            )
            .await;
        assert_eq!(result, (StatusCode::OK, json!({"status":"updated"})));
    }
    for (provider, subject) in [
        ("google", &google),
        ("discord", &discord),
        ("steam", &steam),
        ("local", &local),
    ] {
        let (status, result) = fixture
            .flow(
                None,
                json!({"operation":"login","provider":provider}),
                provider,
                subject,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(&result["login"]["user"]["id"], user);
        let next = str_field(&result["login"], "token");
        let retained = fixture
            .api("GET", "communities", Some(next), Value::Null, 200)
            .await;
        assert_eq!(retained["items"][0]["id"], community["id"]);
    }

    // The simulated user endpoints emit identical emails for these distinct subjects.
    let other = fixture.register("discord", &subject()).await;
    assert_ne!(&other["user"]["id"], user);
    assert_ne!(
        &fixture.register("steam", &subject()).await["user"]["id"],
        user
    );
    assert_ne!(
        &fixture.register("local", &subject()).await["user"]["id"],
        user
    );
    let other_token = str_field(&other, "token");
    let (status, result) = fixture
        .flow(
            Some(other_token),
            json!({"operation":"link","provider":"google"}),
            "google",
            &google,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(result["error"], "external_identity_in_use");

    let list = fixture
        .api("GET", "me/external-accounts", Some(token), Value::Null, 200)
        .await;
    assert_eq!(list["accounts"].as_array().unwrap().len(), 4);
    assert_eq!(list["has_password"], false);
    let discord_id = str_field(
        list["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["provider"] == "discord")
            .unwrap(),
        "id",
    );
    let external = format!("me/external-accounts/{discord_id}");
    let result = fixture
        .flow(
            Some(token),
            json!({"operation":"profile","account":discord_id}),
            "discord",
            &discord,
        )
        .await;
    assert_eq!(result.0, StatusCode::OK);
    let profile_route = format!("users/{}/profile", user.as_str().unwrap());
    let private = fixture
        .api("GET", &profile_route, Some(token), Value::Null, 200)
        .await;
    assert_eq!(private["accounts"], json!([]));
    assert!(private["display_name"].is_null());
    fixture
        .api("GET", &profile_route, Some(other_token), Value::Null, 404)
        .await;
    let mut connection = fixture.pool.acquire().await.unwrap();
    invitations::add_member(
        &mut connection,
        community["id"].as_str().unwrap().parse().unwrap(),
        str_field(&other["user"], "id").parse().unwrap(),
    )
    .await
    .unwrap();
    drop(connection);
    fixture
        .api(
            "PUT",
            &external,
            Some(token),
            json!({"visible":true,"sign_in_enabled":false}),
            204,
        )
        .await;
    fixture
        .api(
            "PUT",
            &format!("{external}/profile"),
            Some(token),
            json!({"display_name":true}),
            204,
        )
        .await;
    let visible = fixture
        .api("GET", &profile_route, Some(other_token), Value::Null, 200)
        .await;
    assert_eq!(visible["accounts"][0]["profile"]["name"], "Discord person");
    assert_eq!(visible["display_name"], "Discord person");
    assert!(visible["accounts"][0].get("subject").is_none());
    let failed = fixture
        .flow(
            None,
            json!({"operation":"login","provider":"discord"}),
            "discord",
            &discord,
        )
        .await;
    assert_eq!(failed.1["error"], "external_sign_in_disabled");

    fixture
        .api("DELETE", &external, Some(token), Value::Null, 204)
        .await;
    let purpose = json!({"operation":"link","provider":"discord","sign_in_enabled":false});
    assert_eq!(
        fixture
            .flow(Some(token), purpose, "discord", &discord)
            .await
            .0,
        StatusCode::OK
    );
    let list = fixture
        .api("GET", "me/external-accounts", Some(token), Value::Null, 200)
        .await;
    let accounts = list["accounts"].as_array().unwrap();
    for row in accounts.iter().filter(|row| row["provider"] != "google") {
        fixture
            .api(
                "DELETE",
                &format!("me/external-accounts/{}", str_field(row, "id")),
                Some(token),
                Value::Null,
                204,
            )
            .await;
    }
    let last = accounts
        .iter()
        .find(|row| row["provider"] == "google")
        .unwrap();
    let path = format!("me/external-accounts/{}", str_field(last, "id"));
    assert_eq!(
        fixture
            .api("DELETE", &path, Some(token), Value::Null, 409)
            .await["error"],
        "last_authentication_method"
    );
    assert_eq!(
        fixture
            .api(
                "PUT",
                &path,
                Some(token),
                json!({"sign_in_enabled":false}),
                409
            )
            .await["error"],
        "last_authentication_method"
    );

    let session = str_field(&login["session"], "id");
    sqlx::query("UPDATE relay.sessions SET identity_verified_at = NULL WHERE id = $1")
        .bind(session.parse::<uuid::Uuid>().unwrap())
        .execute(&fixture.pool)
        .await
        .unwrap();
    assert_eq!(
        fixture
            .api(
                "POST",
                "me/federation",
                Some(token),
                json!({"operation":"link","provider":"discord"}),
                409
            )
            .await["error"],
        "verification_required"
    );
    assert_eq!(
        fixture
            .flow(
                Some(token),
                json!({"operation":"verify","provider":"google"}),
                "google",
                &google
            )
            .await
            .0,
        StatusCode::OK
    );
    fixture
        .api("DELETE", "sessions/current", Some(token), Value::Null, 204)
        .await;
    fixture
        .api("GET", "me", Some(token), Value::Null, 401)
        .await;
    let renewed = fixture
        .flow(
            None,
            json!({"operation":"login","provider":"google"}),
            "google",
            &google,
        )
        .await;
    assert_eq!(&renewed.1["login"]["user"]["id"], user);
    assert_ne!(renewed.1["login"]["session"]["id"], session);
    let fresh = str_field(&renewed.1["login"], "token");
    let fresh_id = str_field(&renewed.1["login"]["session"], "id")
        .parse::<uuid::Uuid>()
        .unwrap();
    sqlx::query(
        "UPDATE relay.sessions SET created_at = now() - interval '2 days',
        expires_at = now() - interval '1 day' WHERE id = $1",
    )
    .bind(fresh_id)
    .execute(&fixture.pool)
    .await
    .unwrap();
    fixture
        .api("GET", "me", Some(fresh), Value::Null, 401)
        .await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn federated_sessions_authorize_realtime_and_media_until_revoked() {
    use futures_util::{SinkExt, StreamExt};
    use prost::Message as _;
    use relay_client_sdk::{
        control::Control,
        federation::{Completion, SignIn},
    };
    use relay_protocol::v1::{ClientHello, Envelope, PROTOCOL_MAJOR, envelope::Payload};
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Message, client::IntoClientRequest},
    };
    use uuid::Uuid;

    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    let origin = format!("http://{address}");
    let fixture = Fixture::on_origin(Url::parse(&origin).unwrap()).await;
    let router = fixture.app.clone();
    let server = tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
    let sdk = Control::new(&origin).unwrap();
    let providers = sdk.identity_providers().await.unwrap();
    assert!(
        providers
            .providers
            .iter()
            .any(|provider| provider.id == "steam")
    );
    let signing_in = sdk
        .start_sign_in(SignIn::Register {
            provider: "steam".into(),
            username: random_username(),
            invitation: fixture.invite().await,
        })
        .await
        .unwrap();
    assert!(matches!(
        sdk.complete_federation(&signing_in, None).await.unwrap(),
        Completion::Pending
    ));
    let browser = Attempt {
        id: signing_in.id.to_string(),
        browser: signing_in.browser_url.clone(),
        pairing: signing_in.pairing_code.clone(),
        proof: "opaque-sdk-proof".into(),
    };
    fixture.proof(&browser, &subject(), "steam", "valid").await;
    let Completion::SignedIn { login: account } =
        sdk.complete_federation(&signing_in, None).await.unwrap()
    else {
        panic!("the browser assertion must produce a desktop session");
    };
    let token = account.token.as_str();
    let connected = sdk.external_accounts(token).await.unwrap();
    assert_eq!(connected.accounts[0].provider.as_deref(), Some("steam"));
    assert!(!connected.has_password);
    let community = fixture
        .api(
            "POST",
            "communities",
            Some(token),
            json!({"name":"Federated voice"}),
            201,
        )
        .await;
    let channels = format!("communities/{}/channels", str_field(&community, "id"));
    let room = fixture
        .api(
            "POST",
            &channels,
            Some(token),
            json!({"name":"Voice","kind":"voice","minimum_role":"member"}),
            201,
        )
        .await;
    let room = str_field(&room, "id");
    let grant = fixture
        .api(
            "POST",
            &format!("{channels}/{room}/voice-grants"),
            Some(token),
            Value::Null,
            201,
        )
        .await;
    let authorize = || {
        let request = Request::post("/internal/v1/voice/authorize")
            .header(header::AUTHORIZATION, format!("Bearer {}", fixture.node))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"token":grant["token"],"room_id":room}).to_string(),
            ))
            .unwrap();
        fixture.media.clone().oneshot(request)
    };
    let admission = authorize().await.unwrap();
    assert_eq!(admission.status(), StatusCode::OK);
    let authorization: Value =
        serde_json::from_slice(&to_bytes(admission.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(authorization["user_id"], account.user.id.to_string());

    let mut request = format!("ws://{address}/api/v1/realtime")
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    let (mut realtime, _) = connect_async(request.clone()).await.unwrap();
    let hello = Envelope {
        protocol_major: PROTOCOL_MAJOR,
        message_id: Uuid::new_v4().to_string(),
        payload: Some(Payload::ClientHello(ClientHello {
            supported_protocol_majors: vec![PROTOCOL_MAJOR],
        })),
        cursor: None,
    };
    realtime
        .send(Message::Binary(hello.encode_to_vec().into()))
        .await
        .unwrap();
    let connected = tokio::time::timeout(Duration::from_secs(5), realtime.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(
        Envelope::decode(connected.into_data()).unwrap().payload,
        Some(Payload::ServerHello(_))
    ));
    fixture
        .api("DELETE", "sessions/current", Some(token), Value::Null, 204)
        .await;
    assert!(connect_async(request).await.is_err());
    assert_ne!(authorize().await.unwrap().status(), StatusCode::OK);
    server.abort();
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn federation_consumes_attempts_and_invites_atomically() {
    let fixture = Fixture::new().await;
    let subject = subject();
    fixture.api("POST", "auth/federation", None,
        json!({"operation":"register","provider":"steam","username":random_username(),"invitation":"invalid"}), 400).await;
    let make = |invitation| json!({"operation":"register","provider":"steam","username":random_username(),"invitation":invitation});
    let first_invite = fixture.invite().await;
    let second_invite = fixture.invite().await;
    let (a, b) = tokio::join!(
        fixture.start(None, make(&first_invite)),
        fixture.start(None, make(&second_invite))
    );
    tokio::join!(
        fixture.proof(&a, &subject, "steam", "valid"),
        fixture.proof(&b, &subject, "steam", "valid")
    );
    let (first, second) = tokio::join!(fixture.complete(&a, None), fixture.complete(&b, None));
    assert!(matches!(
        (first.0, second.0),
        (StatusCode::OK, StatusCode::CONFLICT) | (StatusCode::CONFLICT, StatusCode::OK)
    ));
    let losing_invite = if first.0 == StatusCode::OK {
        second_invite
    } else {
        first_invite
    };
    assert!(
        invitations::is_available(&fixture.pool, &invitations::digest(&losing_invite).unwrap())
            .await
            .unwrap()
    );
    assert_eq!(
        fixture.complete(&a, None).await.1["error"],
        "authentication_attempt_ended"
    );

    let start_login =
        |provider| fixture.start(None, json!({"operation":"login","provider":provider}));
    let canceled = start_login("steam").await;
    fixture
        .api(
            "POST",
            &canceled.path("cancel"),
            None,
            json!({"proof":canceled.proof}),
            204,
        )
        .await;
    assert_eq!(
        fixture.complete(&canceled, None).await.1["error"],
        "authentication_attempt_ended"
    );
    let expired = start_login("steam").await;
    sqlx::query("UPDATE relay.federation_attempts SET expires_at = now() WHERE id = $1")
        .bind(expired.id.parse::<uuid::Uuid>().unwrap())
        .execute(&fixture.pool)
        .await
        .unwrap();
    assert_eq!(
        fixture.complete(&expired, None).await.1["error"],
        "authentication_attempt_ended"
    );
    let malformed = start_login("steam").await;
    fixture
        .proof(&malformed, &subject, "steam", "malformed")
        .await;
    assert_eq!(
        fixture.complete(&malformed, None).await.1["status"],
        "pending"
    );
    let invalid = start_login("steam").await;
    fixture.proof(&invalid, &subject, "steam", "invalid").await;
    assert_eq!(
        fixture.complete(&invalid, None).await.1["error"],
        "invalid_provider_response"
    );

    let denied = start_login("discord").await;
    let (authorization, cookie) = fixture.pair(&denied).await;
    let params: BTreeMap<_, _> = authorization.query_pairs().into_owned().collect();
    let mut callback = Url::parse(&params["redirect_uri"]).unwrap();
    callback.query_pairs_mut().extend_pairs([
        ("state", params["state"].as_str()),
        ("error", "access_denied"),
        ("iss", DISCORD),
    ]);
    assert_eq!(
        fixture.callback(&callback, Some(&cookie)).await,
        StatusCode::SEE_OTHER
    );
    assert_eq!(
        fixture.complete(&denied, None).await.1["error"],
        "authorization_denied"
    );

    let offline = start_login("offline").await;
    let body = serde_urlencoded::to_string([("code", &offline.pairing)]).unwrap();
    let response = fixture
        .app
        .clone()
        .oneshot(
            Request::post(offline.browser.path())
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        fixture.complete(&offline, None).await.1["error"],
        "provider_unavailable"
    );
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn concurrent_linking_has_one_owner_and_unlinking_preserves_an_authentication_method() {
    let fixture = Fixture::new().await;
    let first = fixture.register("steam", &subject()).await;
    let second = fixture.register("google", &subject()).await;
    let first_token = str_field(&first, "token");
    let second_token = str_field(&second, "token");
    let discord_subject = subject();
    let connect = || json!({"operation":"link","provider":"discord"});
    let (left, right) = tokio::join!(
        fixture.start(Some(first_token), connect()),
        fixture.start(Some(second_token), connect())
    );
    tokio::join!(
        fixture.proof(&left, &discord_subject, "discord", "valid"),
        fixture.proof(&right, &discord_subject, "discord", "valid")
    );
    assert_eq!(
        fixture.complete(&left, Some(second_token)).await.1["error"],
        "authentication_attempt_ended"
    );
    let (left, right) = tokio::join!(
        fixture.complete(&left, Some(first_token)),
        fixture.complete(&right, Some(second_token))
    );
    let (winning_token, loser) = if left.0 == StatusCode::OK {
        (first_token, right)
    } else {
        (second_token, left)
    };
    assert_eq!(loser.0, StatusCode::CONFLICT);
    assert_eq!(loser.1["error"], "external_identity_in_use");
    let accounts = fixture
        .api(
            "GET",
            "me/external-accounts",
            Some(winning_token),
            Value::Null,
            200,
        )
        .await;
    let [first, second] = accounts["accounts"].as_array().unwrap().as_slice() else {
        panic!("the winning account must have two sign-in methods");
    };
    let first = format!("me/external-accounts/{}", str_field(first, "id"));
    let second = format!("me/external-accounts/{}", str_field(second, "id"));
    let (first, second) = tokio::join!(
        fixture.request("DELETE", &first, Some(winning_token), Value::Null),
        fixture.request("DELETE", &second, Some(winning_token), Value::Null)
    );
    assert!(matches!(
        (first.0, second.0),
        (StatusCode::CONFLICT, StatusCode::NO_CONTENT)
            | (StatusCode::NO_CONTENT, StatusCode::CONFLICT)
    ));
    let accounts = fixture
        .api(
            "GET",
            "me/external-accounts",
            Some(winning_token),
            Value::Null,
            200,
        )
        .await;
    assert_eq!(accounts["accounts"].as_array().unwrap().len(), 1);
}
