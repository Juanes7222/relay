use std::num::NonZeroU16;

use axum::{
    Form, Json, Router,
    extract::{RawQuery, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Acquire, PgConnection, PgPool, types::Json as DbJson};
use uuid::Uuid;

use crate::{
    api::{App, Body, Ids, bearer},
    credentials::{new_token, token_hash},
    domain,
    error::{ApiError, Result},
    identity::{Actor, Login, confirm_session, mark_verified},
    invitations,
};

mod accounts;
mod browser_page;
mod providers;

use browser_page::{Page, browser_headers};
use providers::{Exchange, Failure, Provider, Verified};
pub(crate) use providers::{Federation, from_env};

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/auth/providers", get(directory))
        .route("/auth/federation", post(start_public))
        .route("/auth/federation/{id}/browser", get(browser).post(pair))
        .route("/auth/federation/callback/{provider}", get(callback))
        .merge(browser_page::routes())
        .route("/auth/federation/{id}/complete", post(complete))
        .route("/auth/federation/{id}/cancel", post(cancel))
        .route("/me/federation", post(start_authenticated))
        .route("/me/federation/browser", post(start_authenticated_browser))
        .merge(accounts::routes())
}

#[derive(Serialize)]
struct Directory {
    providers: Vec<ProviderSummary>,
    legacy_registration: bool,
    open_federated_registration: bool,
}

#[derive(Serialize)]
pub(super) struct ProviderSummary {
    id: String,
    label: String,
}

fn summaries(app: &App) -> Vec<ProviderSummary> {
    app.federation
        .iter()
        .flat_map(|federation| &federation.providers)
        .map(|(id, provider)| ProviderSummary {
            id: id.clone(),
            label: provider.label.clone(),
        })
        .collect()
}

async fn directory(State(app): State<App>) -> Json<Directory> {
    Json(Directory {
        providers: summaries(&app),
        legacy_registration: app.legacy_registration,
        open_federated_registration: app.open_federated_registration,
    })
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum PublicRequest {
    Login {
        provider: String,
    },
    Register {
        provider: String,
        username: String,
        invitation: Option<String>,
    },
    Continue {
        provider: String,
        invitation: Option<String>,
        loopback_port: NonZeroU16,
        loopback_key: Uuid,
    },
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum AuthenticatedRequest {
    Link {
        provider: String,
        #[serde(default = "enabled")]
        sign_in_enabled: bool,
    },
    Verify {
        provider: String,
    },
    Profile {
        account: Uuid,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthenticatedBrowserRequest {
    request: AuthenticatedRequest,
    loopback_port: NonZeroU16,
    loopback_key: Uuid,
}

const fn enabled() -> bool {
    true
}

#[derive(PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
enum Operation {
    Login,
    Register,
    Continue,
    Link,
    Verify,
    Profile,
}

impl Operation {
    fn name(&self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Register => "register",
            Self::Continue => "continue",
            Self::Link => "link",
            Self::Verify => "verify",
            Self::Profile => "profile",
        }
    }

    fn browser_title(&self) -> &'static str {
        match self {
            Self::Login => "Sign in to Relay",
            Self::Register => "Create a Relay account",
            Self::Continue => "Continue to Relay",
            Self::Link => "Connect an account to Relay",
            Self::Verify => "Verify your Relay account",
            Self::Profile => "Import an external profile into Relay",
        }
    }
}

struct Start<'a> {
    provider: &'a str,
    operation: Operation,
    actor: Option<Actor>,
    account: Option<Uuid>,
    sign_in_enabled: bool,
    username: Option<String>,
    invitation: Option<[u8; 32]>,
    loopback: Option<(NonZeroU16, Uuid)>,
}

#[derive(Serialize)]
struct Started {
    id: Uuid,
    browser_url: Url,
    #[serde(skip_serializing_if = "Option::is_none")]
    pairing_code: Option<String>,
    proof: String,
}

async fn start_public(
    State(app): State<App>,
    Body(input): Body<PublicRequest>,
) -> Result<(StatusCode, Json<Started>)> {
    let (provider, operation, username, invitation, loopback) = match &input {
        PublicRequest::Login { provider } => (provider, Operation::Login, None, None, None),
        PublicRequest::Register {
            provider,
            username,
            invitation,
        } => (
            provider,
            Operation::Register,
            Some(domain::username(username)?),
            registration_invitation(&app, invitation.as_deref())?,
            None,
        ),
        PublicRequest::Continue {
            provider,
            invitation,
            loopback_port,
            loopback_key,
        } => (
            provider,
            Operation::Continue,
            None,
            invitation.as_deref().map(invitations::digest).transpose()?,
            Some((*loopback_port, *loopback_key)),
        ),
    };
    start(
        &app,
        Start {
            provider,
            operation,
            actor: None,
            account: None,
            sign_in_enabled: true,
            username,
            invitation,
            loopback,
        },
    )
    .await
}

fn registration_invitation(app: &App, invitation: Option<&str>) -> Result<Option<[u8; 32]>> {
    match invitation {
        Some(token) => invitations::digest(token).map(Some),
        None if app.open_federated_registration => Ok(None),
        None => Err(ApiError::Invalid("invitation_required")),
    }
}

async fn start_authenticated(
    State(app): State<App>,
    actor: Actor,
    Body(input): Body<AuthenticatedRequest>,
) -> Result<(StatusCode, Json<Started>)> {
    start_account_operation(&app, actor, input, None).await
}

async fn start_authenticated_browser(
    State(app): State<App>,
    actor: Actor,
    Body(input): Body<AuthenticatedBrowserRequest>,
) -> Result<(StatusCode, Json<Started>)> {
    start_account_operation(
        &app,
        actor,
        input.request,
        Some((input.loopback_port, input.loopback_key)),
    )
    .await
}

async fn start_account_operation(
    app: &App,
    actor: Actor,
    input: AuthenticatedRequest,
    loopback: Option<(NonZeroU16, Uuid)>,
) -> Result<(StatusCode, Json<Started>)> {
    let (provider, operation, account, sign_in_enabled) = match input {
        AuthenticatedRequest::Link {
            provider,
            sign_in_enabled,
        } => (provider, Operation::Link, None, sign_in_enabled),
        AuthenticatedRequest::Verify { provider } => (provider, Operation::Verify, None, true),
        AuthenticatedRequest::Profile { account } => {
            let external = accounts::owned(&app.pool, actor.user_id, account).await?;
            let federation = app.federation.as_deref().ok_or_else(provider_unavailable)?;
            let (provider, _) = federation
                .providers
                .iter()
                .find(|(_, provider)| provider.authority() == external.authority)
                .ok_or_else(provider_unavailable)?;
            (provider.clone(), Operation::Profile, Some(account), true)
        }
    };
    start(
        app,
        Start {
            provider: &provider,
            operation,
            actor: Some(actor),
            account,
            sign_in_enabled,
            username: None,
            invitation: None,
            loopback,
        },
    )
    .await
}

fn provider_unavailable() -> ApiError {
    Failure::Unavailable.api()
}

fn configured<'a>(app: &'a App, id: &str) -> Result<(&'a Federation, &'a Provider)> {
    let federation = app.federation.as_deref().ok_or_else(provider_unavailable)?;
    let provider = federation
        .providers
        .get(id)
        .ok_or_else(provider_unavailable)?;
    Ok((federation, provider))
}

async fn start(app: &App, input: Start<'_>) -> Result<(StatusCode, Json<Started>)> {
    let (federation, provider) = configured(app, input.provider)?;
    federation.starts.check(match &input.actor {
        Some(actor) => actor.user_id.to_string(),
        None => format!("{}/{}", input.provider, input.operation.name()),
    })?;
    if let Some(digest) = &input.invitation
        && !invitations::is_available(&app.pool, digest).await?
    {
        return Err(ApiError::Invalid("invalid_invitation"));
    }
    let (mut launch_token, mut launch_hash) = new_token()?;
    let (loopback_port, loopback_key) = input.loopback.map_or((None, None), |(port, key)| {
        (Some(i32::from(port.get())), Some(key))
    });
    if loopback_port.is_none() {
        launch_token.truncate(12);
        launch_hash = Sha256::digest(launch_token.as_bytes()).into();
    }
    let (proof, polling_hash) = new_token()?;
    let mut tx = app.pool.begin().await?;
    if let Some(actor) = &input.actor {
        confirm_session(
            &mut tx,
            actor.user_id,
            actor.session_id,
            input.operation == Operation::Link,
        )
        .await?;
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO relay.federation_attempts
         (provider, authority, operation, user_id, session_id, account_id, username, invitation_hash,
          polling_hash, pairing_hash, sign_in_enabled, loopback_port, loopback_key)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) RETURNING id",
    )
    .bind(input.provider).bind(provider.authority()).bind(input.operation)
    .bind(input.actor.as_ref().map(|actor| actor.user_id)).bind(input.actor.map(|actor| actor.session_id))
    .bind(input.account).bind(input.username).bind(input.invitation.as_ref().map(<[u8; 32]>::as_slice))
    .bind(polling_hash.as_slice()).bind(launch_hash.as_slice()).bind(input.sign_in_enabled)
    .bind(loopback_port).bind(loopback_key)
    .fetch_one(&mut *tx).await?;
    tx.commit().await?;
    let mut browser_url = federation.origin.clone();
    browser_url.set_path(&format!("/api/v1/auth/federation/{id}/browser"));
    let pairing_code = if loopback_port.is_some() {
        browser_url.set_fragment(Some(&launch_token));
        None
    } else {
        Some(launch_token)
    };
    Ok((
        StatusCode::CREATED,
        Json(Started {
            id,
            browser_url,
            pairing_code,
            proof,
        }),
    ))
}

async fn browser(State(app): State<App>, Ids(id): Ids<Uuid>) -> Result<Response> {
    let attempt = sqlx::query_as::<_, (Operation, bool)>(
        "SELECT operation, loopback_port IS NOT NULL FROM relay.federation_attempts WHERE id = $1
          AND pairing_hash IS NOT NULL AND expires_at > clock_timestamp()",
    )
    .bind(id)
    .fetch_optional(&app.pool)
    .await?;
    Ok(match attempt {
        Some((_, true)) => Page::Launching.response(),
        Some((operation, false)) => Page::Pairing(operation.browser_title()).response(),
        None => Page::Expired.response(),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pairing {
    code: String,
}

#[derive(sqlx::FromRow)]
struct Paired {
    provider: String,
    authority: String,
    operation: Operation,
}

async fn pair(
    State(app): State<App>,
    Ids(id): Ids<Uuid>,
    Form(input): Form<Pairing>,
) -> Result<Response> {
    let code = input.code.trim();
    let manual = code.len() == 12
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    let pairing_hash = if manual {
        Sha256::digest(code.as_bytes()).into()
    } else if let Some(hash) = token_hash(code) {
        hash
    } else {
        return Ok(Page::Expired.response());
    };
    let (state_token, state_hash) = new_token()?;
    let (browser_token, browser_hash) = new_token()?;
    let (verifier, _) = new_token()?;
    let (nonce, _) = new_token()?;
    let Some(paired) = sqlx::query_as::<_, Paired>(
        "UPDATE relay.federation_attempts SET pairing_hash = NULL, state_hash = $3,
         browser_hash = $4, verifier = $5, nonce = $6
         WHERE id = $1 AND pairing_hash = $2 AND (loopback_port IS NULL) = $7
           AND expires_at > clock_timestamp()
         RETURNING provider, authority, operation",
    )
    .bind(id)
    .bind(pairing_hash.as_slice())
    .bind(state_hash.as_slice())
    .bind(browser_hash.as_slice())
    .bind(&verifier)
    .bind(&nonce)
    .bind(manual)
    .fetch_optional(&app.pool)
    .await?
    else {
        return Ok(if manual {
            Page::BadPairing.response()
        } else {
            Page::Expired.response()
        });
    };
    let (federation, provider) = match configured(&app, &paired.provider) {
        Ok((config, provider)) if provider.authority() == paired.authority => (config, provider),
        _ => {
            let page =
                set_outcome(&app.pool, id, Outcome::Failed(Failure::Unavailable), None).await?;
            return Ok(page.response());
        }
    };
    let state = format!("{id}.{state_token}");
    let exchange = Exchange {
        callback: callback_url(federation, &paired.provider),
        state: &state,
        pkce: &verifier,
        nonce: &nonce,
        profile: paired.operation == Operation::Profile,
    };
    match tokio::time::timeout(
        std::time::Duration::from_secs(7),
        federation.authorization_url(provider, exchange),
    )
    .await
    .unwrap_or(Err(Failure::Unavailable))
    {
        Ok(url) => {
            let mut response = Redirect::to(url.as_str()).into_response();
            browser_headers(response.headers_mut());
            response.headers_mut().insert(
                header::SET_COOKIE,
                cookie(federation, id, &browser_token, 300)?,
            );
            Ok(response)
        }
        Err(error) => {
            report_failure(&paired.provider, error);
            let page = set_outcome(&app.pool, id, Outcome::Failed(error), None).await?;
            Ok(page.response())
        }
    }
}

fn callback_url(config: &Federation, provider: &str) -> Url {
    let mut url = config.origin.clone();
    url.set_path(&format!("/api/v1/auth/federation/callback/{provider}"));
    url
}

fn cookie_name(config: &Federation, id: Uuid) -> String {
    let prefix = if config.origin.scheme() == "https" {
        "__Host-"
    } else {
        ""
    };
    format!("{prefix}relay-federation-{id}")
}

fn cookie(config: &Federation, id: Uuid, token: &str, max_age: u16) -> Result<HeaderValue> {
    let name = cookie_name(config, id);
    let secure = if config.origin.scheme() == "https" {
        "; Secure"
    } else {
        ""
    };
    HeaderValue::from_str(&format!(
        "{name}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"
    ))
    .map_err(|_| ApiError::Internal)
}

fn cookie_hash(headers: &HeaderMap, name: &str) -> Option<[u8; 32]> {
    let mut values = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|value| value.trim().split_once('='))
        .filter(|(key, _)| *key == name)
        .map(|(_, value)| value);
    let value = values.next()?;
    values.next().is_none().then(|| token_hash(value)).flatten()
}

#[derive(Deserialize)]
struct CallbackState {
    state: String,
}

#[derive(sqlx::FromRow)]
struct Claimed {
    operation: Operation,
    verifier: String,
    nonce: String,
    loopback_port: Option<i32>,
    loopback_key: Option<Uuid>,
}

async fn callback(
    State(app): State<App>,
    Ids(provider_id): Ids<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Result<Response> {
    let expired = || Page::Expired.response();
    let Some(query) = query.filter(|query| query.len() <= 8192) else {
        return Ok(expired());
    };
    let Ok(input) = serde_urlencoded::from_str::<CallbackState>(&query) else {
        return Ok(expired());
    };
    let Some((id, secret)) = input.state.split_once('.') else {
        return Ok(expired());
    };
    let (Ok(id), Some(digest)) = (id.parse::<Uuid>(), token_hash(secret)) else {
        return Ok(expired());
    };
    let Ok((federation, provider)) = configured(&app, &provider_id) else {
        return Ok(expired());
    };
    let Some(browser_hash) = cookie_hash(&headers, &cookie_name(federation, id)) else {
        return Ok(expired());
    };
    let Some(attempt) = sqlx::query_as::<_, Claimed>(
        "WITH matched AS (
            SELECT id, verifier, nonce FROM relay.federation_attempts
            WHERE id = $1 AND provider = $2 AND authority = $3 AND state_hash = $4 AND browser_hash = $5
              AND expires_at > clock_timestamp() FOR UPDATE
         )
         UPDATE relay.federation_attempts attempt
         SET state_hash = NULL, browser_hash = NULL, verifier = NULL, nonce = NULL
         FROM matched WHERE attempt.id = matched.id
         RETURNING attempt.operation, matched.verifier, matched.nonce, attempt.loopback_port, attempt.loopback_key",
    ).bind(id).bind(&provider_id).bind(provider.authority()).bind(digest.as_slice()).bind(browser_hash.as_slice())
    .fetch_optional(&app.pool).await? else { return Ok(expired()); };
    let exchange = Exchange {
        callback: callback_url(federation, &provider_id),
        state: &input.state,
        pkce: &attempt.verifier,
        nonce: &attempt.nonce,
        profile: attempt.operation == Operation::Profile,
    };
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        federation.verify(provider, exchange, &query),
    )
    .await
    .unwrap_or(Err(Failure::Unavailable));
    let (outcome, receipt) = match result {
        Ok(verified) => (
            Outcome::Verified(verified),
            attempt.loopback_port.map(|_| new_token()).transpose()?,
        ),
        Err(error) => {
            report_failure(&provider_id, error);
            (Outcome::Failed(error), None)
        }
    };
    let page = set_outcome(
        &app.pool,
        id,
        outcome,
        receipt.as_ref().map(|(_, hash)| hash),
    )
    .await?;
    let destination = match (page, attempt.loopback_port, attempt.loopback_key, receipt) {
        (Page::Finished, Some(port), Some(key), Some((receipt, _))) => {
            format!("http://127.0.0.1:{port}/relay/federation/{key}/{receipt}")
        }
        _ => page.destination().into(),
    };
    let mut response = Redirect::to(&destination).into_response();
    browser_headers(response.headers_mut());
    response
        .headers_mut()
        .insert(header::SET_COOKIE, cookie(federation, id, "", 0)?);
    Ok(response)
}

fn report_failure(provider: &str, error: Failure) {
    tracing::info!(provider, reason = ?error, "federation provider verification failed");
}

#[derive(Deserialize, Serialize)]
enum Outcome {
    Verified(Verified),
    Failed(Failure),
}

async fn set_outcome(
    pool: &PgPool,
    id: Uuid,
    mut outcome: Outcome,
    receipt_hash: Option<&[u8; 32]>,
) -> Result<Page> {
    let mut tx = pool.begin().await?;
    if let Outcome::Verified(verified) = &mut outcome
        && let Some(nonce) = verified.steam_nonce.take()
    {
        let inserted = sqlx::query(
            "INSERT INTO relay.steam_response_nonces (nonce) VALUES ($1) ON CONFLICT DO NOTHING",
        )
        .bind(nonce)
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() == 0 {
            report_failure("steam", Failure::Replay);
            outcome = Outcome::Failed(Failure::Replay);
        }
    }
    let (page, receipt_hash) = match &outcome {
        Outcome::Verified(_) => (Page::Finished, receipt_hash),
        Outcome::Failed(Failure::Denied) => (Page::Canceled, None),
        Outcome::Failed(_) => (Page::Failed, None),
    };
    let updated = sqlx::query(
        "UPDATE relay.federation_attempts SET outcome = $2, state_hash = NULL, browser_hash = NULL,
        verifier = NULL, nonce = NULL, receipt_hash = $3
        WHERE id = $1 AND expires_at > clock_timestamp()",
    )
    .bind(id)
    .bind(DbJson(outcome))
    .bind(receipt_hash.map(<[u8; 32]>::as_slice))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(if updated.rows_affected() == 1 {
        page
    } else {
        Page::Expired
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    proof: String,
    receipt: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Completion {
    provider: String,
    authority: String,
    operation: Operation,
    user_id: Option<Uuid>,
    session_id: Option<Uuid>,
    account_id: Option<Uuid>,
    sign_in_enabled: bool,
    username: Option<String>,
    invitation_hash: Option<Vec<u8>>,
    outcome: Option<DbJson<Outcome>>,
    browser_handoff: bool,
    receipt_hash: Option<Vec<u8>>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Completed {
    Pending,
    SignedIn { login: Login },
    Updated,
}

fn proof_hash(input: &Proof) -> Result<[u8; 32]> {
    token_hash(&input.proof).ok_or(ApiError::Invalid("invalid_authentication_attempt"))
}

fn session_hash(headers: &HeaderMap) -> Option<[u8; 32]> {
    bearer(headers).ok().and_then(token_hash)
}

async fn complete(
    State(app): State<App>,
    Ids(id): Ids<Uuid>,
    headers: HeaderMap,
    Body(input): Body<Proof>,
) -> Result<Json<Completed>> {
    let proof = proof_hash(&input)?;
    let session = session_hash(&headers);
    let mut tx = app.pool.begin().await?;
    let attempt: Completion = sqlx::query_as(
        "SELECT provider, authority, operation, user_id, session_id, account_id,
                username, invitation_hash, outcome, sign_in_enabled, receipt_hash,
                loopback_port IS NOT NULL AS browser_handoff
         FROM relay.federation_attempts attempt
         WHERE id = $1 AND polling_hash = $2 AND expires_at > clock_timestamp()
           AND (session_id IS NULL OR EXISTS (SELECT 1 FROM relay.sessions WHERE id = attempt.session_id
                AND user_id = attempt.user_id AND token_hash = $3 AND expires_at > clock_timestamp()))
         FOR UPDATE"
    ).bind(id).bind(proof.as_slice()).bind(session.as_ref().map(<[u8; 32]>::as_slice))
        .fetch_optional(&mut *tx).await?.ok_or(ApiError::Invalid("authentication_attempt_ended"))?;
    if attempt.outcome.is_none() {
        return Ok(Json(Completed::Pending));
    }
    if attempt.browser_handoff && matches!(attempt.outcome, Some(DbJson(Outcome::Verified(_)))) {
        let expected = attempt.receipt_hash.as_deref().ok_or(ApiError::Internal)?;
        let receipt = input.receipt.as_deref().and_then(token_hash);
        if receipt.as_ref().map(<[u8; 32]>::as_slice) != Some(expected) {
            return Ok(Json(Completed::Pending));
        }
    }
    let provider = attempt.provider.clone();
    let operation = attempt.operation.name();
    let mut apply = tx.begin().await?;
    let result = apply_outcome(&app, &mut apply, attempt).await;
    if result.is_ok() {
        apply.commit().await?;
    } else {
        apply.rollback().await?;
    }
    sqlx::query("DELETE FROM relay.federation_attempts WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    match result {
        Ok((response, user)) => {
            tracing::info!(%provider, operation, %user, "federation operation completed");
            Ok(Json(response))
        }
        Err(error) => {
            tracing::info!(%provider, operation, reason = ?error, "federation operation rejected");
            Err(error)
        }
    }
}

async fn cancel(
    State(app): State<App>,
    Ids(id): Ids<Uuid>,
    headers: HeaderMap,
    Body(input): Body<Proof>,
) -> Result<StatusCode> {
    let proof = proof_hash(&input)?;
    let session = session_hash(&headers);
    sqlx::query(
        "DELETE FROM relay.federation_attempts attempt
         WHERE id = $1 AND polling_hash = $2 AND expires_at > clock_timestamp()
           AND (session_id IS NULL OR EXISTS (SELECT 1 FROM relay.sessions WHERE id = attempt.session_id
                AND user_id = attempt.user_id AND token_hash = $3 AND expires_at > clock_timestamp()))")
        .bind(id).bind(proof.as_slice()).bind(session.as_ref().map(<[u8; 32]>::as_slice))
        .execute(&app.pool).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn apply_outcome(
    app: &App,
    connection: &mut PgConnection,
    mut attempt: Completion,
) -> Result<(Completed, Uuid)> {
    let verified = match attempt.outcome.take().ok_or(ApiError::Internal)?.0 {
        Outcome::Verified(verified) => verified,
        Outcome::Failed(error) => return Err(error.api()),
    };
    if configured(app, &attempt.provider)?.1.authority() != attempt.authority {
        return Err(provider_unavailable());
    }
    match attempt.operation {
        Operation::Login => {
            accounts::login(connection, &attempt.authority, &verified.subject).await
        }
        Operation::Register => {
            if attempt.invitation_hash.is_none() && !app.open_federated_registration {
                return Err(ApiError::Invalid("invitation_required"));
            }
            accounts::register(connection, attempt, &verified.subject).await
        }
        Operation::Continue => {
            accounts::sign_in_or_register(
                connection,
                attempt,
                &verified.subject,
                app.open_federated_registration,
            )
            .await
        }
        Operation::Link | Operation::Verify | Operation::Profile => {
            let (Some(user), Some(session)) = (attempt.user_id, attempt.session_id) else {
                return Err(ApiError::Internal);
            };
            accounts::lock_user(connection, user).await?;
            confirm_session(
                connection,
                user,
                session,
                attempt.operation == Operation::Link,
            )
            .await?;
            match attempt.operation {
                Operation::Link => {
                    accounts::link(
                        connection,
                        user,
                        &attempt.authority,
                        &verified.subject,
                        attempt.sign_in_enabled,
                    )
                    .await?;
                }
                Operation::Verify => {
                    accounts::verify_link(connection, user, &attempt.authority, &verified.subject)
                        .await?;
                    mark_verified(connection, session).await?;
                }
                Operation::Profile => {
                    accounts::import_profile(
                        connection,
                        user,
                        &attempt.authority,
                        attempt.account_id,
                        verified,
                    )
                    .await?;
                }
                _ => return Err(ApiError::Internal),
            }
            Ok((Completed::Updated, user))
        }
    }
}
