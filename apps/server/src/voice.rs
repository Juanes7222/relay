use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    middleware,
    routing::post,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use relay_protocol::control::{
    VoiceAuthorization, VoiceGrant, VoiceGrantCheck, VoiceTurnCredentials,
};
use ring::hmac;
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::{
    api::{App, Body, Ids, bearer, observe_and_limit},
    communities::lock_role,
    credentials::{new_token, token_hash},
    domain::ChannelKind,
    error::{ApiError, Result},
    identity::Actor,
};

pub(crate) fn routes() -> Router<App> {
    Router::new().route(
        "/communities/{community}/channels/{channel}/voice-grants",
        post(issue),
    )
}

pub(crate) struct TurnIssuer {
    url: String,
    key: hmac::Key,
}

impl TurnIssuer {
    pub(crate) fn from_env() -> anyhow::Result<Option<Self>> {
        fn get(name: &str) -> anyhow::Result<Option<String>> {
            match std::env::var(name) {
                Ok(value) => Ok(Some(value)),
                Err(std::env::VarError::NotPresent) => Ok(None),
                Err(_) => anyhow::bail!("invalid {name}"),
            }
        }
        match (get("RELAY_TURN_URL")?, get("RELAY_TURN_SHARED_SECRET")?) {
            (None, None) => Ok(None),
            (Some(url), Some(secret)) => {
                let server = url
                    .strip_prefix("turn:")
                    .or_else(|| url.strip_prefix("turns:"));
                anyhow::ensure!(
                    server.is_some_and(|server| !server.is_empty()
                        && server.len() <= 256
                        && server.bytes().all(|b| b.is_ascii_graphic())
                        && !server.contains(['/', '@', '#'])),
                    "set RELAY_TURN_URL to a turn: or turns: URI"
                );
                anyhow::ensure!(
                    secret.len() >= 32,
                    "RELAY_TURN_SHARED_SECRET needs at least 32 bytes"
                );
                Ok(Some(Self {
                    url,
                    key: hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret.as_bytes()),
                }))
            }
            _ => anyhow::bail!("set RELAY_TURN_URL and RELAY_TURN_SHARED_SECRET together"),
        }
    }

    pub(crate) fn issue(&self, user: Uuid, expires_at: i64) -> VoiceTurnCredentials {
        let username = format!("{expires_at}:{user}");
        let credential = STANDARD.encode(hmac::sign(&self.key, username.as_bytes()).as_ref());
        VoiceTurnCredentials {
            url: self.url.clone(),
            username,
            credential,
            expires_at,
        }
    }
}

pub(crate) fn internal(app: App) -> Router {
    Router::new()
        .route("/internal/v1/voice/authorize", post(authorize))
        .route("/internal/v1/voice/claim", post(claim))
        .route("/internal/v1/voice/renew", post(renew))
        .layer(DefaultBodyLimit::max(1024))
        .layer(middleware::from_fn_with_state(
            app.clone(),
            observe_and_limit,
        ))
        .with_state(app)
}

async fn issue(
    State(app): State<App>,
    actor: Actor,
    Ids((community, channel)): Ids<(Uuid, Uuid)>,
) -> Result<(StatusCode, Json<VoiceGrant>)> {
    if app.media_key.is_none() {
        return Err(ApiError::Busy);
    }

    let mut tx = app.pool.begin().await?;
    let role = lock_role(&mut tx, community, actor.user_id).await?;
    let allowed = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM relay.channels WHERE community_id = $1 AND id = $2
             AND minimum_role <= $3 AND kind = $4)",
    )
    .bind(community)
    .bind(channel)
    .bind(role)
    .bind(ChannelKind::Voice)
    .fetch_one(&mut *tx)
    .await?;
    if !allowed {
        return Err(ApiError::NotFound);
    }
    let session = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM relay.sessions WHERE id = $1 AND expires_at > clock_timestamp() FOR UPDATE",
    )
    .bind(actor.session_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::Unauthorized)?;

    let (token, hash) = new_token()?;
    let (expires_at, turn_expiry) = sqlx::query_as(
        "INSERT INTO relay.voice_grants (token_hash, session_id, user_id, community_id, channel_id, expires_at)
         SELECT $1, s.id, s.user_id, $2, $3, least(s.expires_at, clock_timestamp() + interval '60 seconds')
         FROM relay.sessions s WHERE s.id = $4 AND s.expires_at > clock_timestamp()
           AND (SELECT count(*) FROM relay.voice_grants WHERE session_id = $4 AND expires_at > clock_timestamp()) < 8
         RETURNING floor(extract(epoch FROM expires_at))::bigint,
             (SELECT floor(extract(epoch FROM least(s.expires_at, clock_timestamp() + interval '1 hour')))::bigint
              FROM relay.sessions s WHERE s.id = $4)",
    ).bind(hash.as_slice()).bind(community).bind(channel).bind(session).fetch_optional(&mut *tx).await?
        .ok_or(ApiError::RateLimited)?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(VoiceGrant {
            room_id: channel,
            token,
            expires_at,
            turn: app
                .turn
                .as_ref()
                .map(|turn| turn.issue(actor.user_id, turn_expiry)),
        }),
    ))
}

async fn authorize(
    State(app): State<App>,
    headers: HeaderMap,
    Body(request): Body<VoiceGrantCheck>,
) -> Result<Json<VoiceAuthorization>> {
    let digest = credentials(&app, &headers, &request)?;
    let (user_id, session_id, room_id, expires_at) = sqlx::query_as(
        "SELECT g.user_id, g.session_id, g.channel_id,
            floor(extract(epoch FROM least(g.expires_at, s.expires_at)))::bigint
         FROM relay.voice_grants g
         JOIN relay.sessions s ON s.id = g.session_id AND s.user_id = g.user_id
         JOIN relay.memberships m ON m.community_id = g.community_id AND m.user_id = s.user_id
         JOIN relay.channels c ON c.community_id = g.community_id AND c.id = g.channel_id
         WHERE g.token_hash = $1 AND g.channel_id = $2 AND c.kind = $3 AND c.minimum_role <= m.role
           AND NOT g.claimed AND g.expires_at > now() AND s.expires_at > now()",
    )
    .bind(digest.as_slice())
    .bind(request.room_id)
    .bind(ChannelKind::Voice)
    .fetch_optional(&app.pool)
    .await?
    .ok_or(ApiError::Unauthorized)?;
    Ok(Json(VoiceAuthorization {
        user_id,
        session_id,
        room_id,
        expires_at,
    }))
}

fn credentials(app: &App, headers: &HeaderMap, request: &VoiceGrantCheck) -> Result<[u8; 32]> {
    let node = token_hash(bearer(headers)?).ok_or(ApiError::Unauthorized)?;
    if !app
        .media_key
        .is_some_and(|key| bool::from(key.ct_eq(&node)))
    {
        return Err(ApiError::Unauthorized);
    }
    token_hash(&request.token).ok_or(ApiError::Unauthorized)
}

async fn claim(
    State(app): State<App>,
    headers: HeaderMap,
    Body(request): Body<VoiceGrantCheck>,
) -> Result<Json<VoiceAuthorization>> {
    lease(app, headers, request, false).await
}

async fn renew(
    State(app): State<App>,
    headers: HeaderMap,
    Body(request): Body<VoiceGrantCheck>,
) -> Result<Json<VoiceAuthorization>> {
    lease(app, headers, request, true).await
}

async fn lease(
    app: App,
    headers: HeaderMap,
    request: VoiceGrantCheck,
    claimed: bool,
) -> Result<Json<VoiceAuthorization>> {
    let digest = credentials(&app, &headers, &request)?;
    let (user_id, session_id, room_id, expires_at) = sqlx::query_as(
        "UPDATE relay.voice_grants g SET claimed = true,
            expires_at = least(s.expires_at, clock_timestamp() + interval '15 seconds')
         FROM relay.sessions s, relay.memberships m, relay.channels c
         WHERE g.token_hash = $1 AND g.channel_id = $2 AND c.kind = $3 AND c.minimum_role <= m.role
           AND g.claimed = $4 AND g.expires_at > clock_timestamp() AND s.expires_at > clock_timestamp()
           AND (s.id, s.user_id) = (g.session_id, g.user_id)
           AND (m.community_id, m.user_id) = (g.community_id, g.user_id)
           AND (c.community_id, c.id) = (g.community_id, g.channel_id)
         RETURNING g.user_id, g.session_id, g.channel_id, floor(extract(epoch FROM g.expires_at))::bigint",
    )
    .bind(digest.as_slice())
    .bind(request.room_id)
    .bind(ChannelKind::Voice)
    .bind(claimed)
    .fetch_optional(&app.pool)
    .await?
    .ok_or(ApiError::Unauthorized)?;
    Ok(Json(VoiceAuthorization {
        user_id,
        session_id,
        room_id,
        expires_at,
    }))
}
