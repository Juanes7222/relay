use std::{
    collections::BTreeMap, env, future::Future, io::Read, net::IpAddr, pin::Pin, time::Duration,
};

use oauth2::{
    AccessToken, AuthType, AuthUrl, AuthorizationCode, ClientId, ClientSecret, CsrfToken,
    EndpointNotSet, EndpointSet, HttpRequest, HttpResponse, PkceCodeChallenge, PkceCodeVerifier,
    RedirectUrl, Scope, TokenResponse, TokenUrl,
    basic::{BasicClient, BasicTokenType},
};
use reqwest::{Client, StatusCode, Url};
use serde::{Deserialize, Serialize};

use crate::error::ApiError;

mod oidc;
mod steam;
#[cfg(test)]
mod tests;

const DISCORD: &str = "https://discord.com";
const GOOGLE: &str = "https://accounts.google.com";
const STEAM: &str = "https://steamcommunity.com/openid";
const MAX_RESPONSE: usize = 256 * 1024;
const MAX_CONFIG_BYTES: usize = 32 * 1024;

type OAuthClient =
    BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>;

#[cfg(test)]
type SimulatedRequest = fn(HttpRequest, &Url) -> Result<HttpResponse, Failure>;

#[derive(Clone)]
pub(super) enum Protocol {
    Discord(Credentials),
    Oidc {
        issuer: String,
        credentials: Credentials,
        auth: AuthType,
    },
    Steam,
}

#[derive(Clone)]
pub(super) struct Credentials {
    id: ClientId,
    secret: Option<ClientSecret>,
}

pub(super) struct Provider {
    pub(super) label: String,
    pub(super) protocol: Protocol,
}

impl Provider {
    pub(super) fn authority(&self) -> &str {
        match &self.protocol {
            Protocol::Discord(_) => DISCORD,
            Protocol::Oidc { issuer, .. } => issuer.as_str(),
            Protocol::Steam => STEAM,
        }
    }
}

pub(crate) struct Federation {
    pub(super) origin: Url,
    pub(super) providers: BTreeMap<String, Provider>,
    pub(super) starts: crate::credentials::RateLimit,
    http: Client,
    #[cfg(test)]
    simulated: Option<SimulatedRequest>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    kind: String,
    label: Option<String>,
    issuer: Option<String>,
    client_id: Option<String>,
    client_secret_env: Option<String>,
    token_auth: Option<String>,
    #[serde(default = "enabled")]
    enabled: bool,
}

const fn enabled() -> bool {
    true
}

pub(crate) fn from_env() -> anyhow::Result<Option<Federation>> {
    let Some(path) = env::var_os("RELAY_FEDERATION_CONFIG") else {
        return Ok(None);
    };
    let origin = env::var("RELAY_PUBLIC_ORIGIN").unwrap_or_default();
    let file = std::fs::File::open(path)
        .map_err(|_| anyhow::anyhow!("could not open RELAY_FEDERATION_CONFIG"))?;
    load(&origin, file).map(Some)
}

fn load(origin: &str, input: impl Read) -> anyhow::Result<Federation> {
    let origin = public_origin(origin)
        .ok_or_else(|| anyhow::anyhow!("federation requires a valid RELAY_PUBLIC_ORIGIN"))?;
    let mut bytes = Vec::new();
    input
        .take(MAX_CONFIG_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!("could not read RELAY_FEDERATION_CONFIG"))?;
    anyhow::ensure!(
        bytes.len() <= MAX_CONFIG_BYTES,
        "federation configuration exceeds 32 KiB"
    );
    let entries: Vec<serde_json::Value> = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("federation configuration must be a JSON array"))?;
    anyhow::ensure!(
        entries.len() <= 16,
        "federation configuration exceeds 16 entries"
    );
    let mut providers = BTreeMap::new();
    for (index, entry) in entries.into_iter().enumerate() {
        match serde_json::from_value::<Entry>(entry) {
            Ok(entry) if !entry.enabled => {}
            Ok(entry) => {
                let id = entry.id.clone();
                match entry.build() {
                    Some(provider)
                        if !providers.contains_key(&id)
                            && !providers.values().any(|existing: &Provider| {
                                existing.authority() == provider.authority()
                            }) =>
                    {
                        providers.insert(id, provider);
                    }
                    _ => tracing::warn!(index, "ignoring invalid or duplicate federation provider"),
                }
            }
            Err(_) => tracing::warn!(index, "ignoring malformed federation provider"),
        }
    }
    anyhow::ensure!(
        !providers.is_empty(),
        "federation requires at least one valid enabled provider"
    );
    Federation::new(origin, providers)
        .ok_or_else(|| anyhow::anyhow!("could not initialize provider HTTPS client"))
}

impl Entry {
    fn build(self) -> Option<Provider> {
        if !valid_id(&self.id) {
            return None;
        }
        let protocol = match self.kind.as_str() {
            "steam"
                if self.id == "steam"
                    && self.issuer.is_none()
                    && self.client_id.is_none()
                    && self.client_secret_env.is_none()
                    && self.token_auth.is_none() =>
            {
                Protocol::Steam
            }
            "discord"
                if self.id == "discord" && self.issuer.is_none() && self.token_auth.is_none() =>
            {
                Protocol::Discord(self.credentials(true)?)
            }
            "google" | "oidc" => {
                let (issuer, default_auth, requires_secret) = if self.kind == "google" {
                    if self.id != "google" || self.issuer.is_some() {
                        return None;
                    }
                    (GOOGLE, AuthType::RequestBody, true)
                } else {
                    if matches!(self.id.as_str(), "discord" | "google" | "steam") {
                        return None;
                    }
                    (self.issuer.as_deref()?, AuthType::BasicAuth, false)
                };
                let parsed = Url::parse(issuer).ok()?;
                if !secure_url(&parsed)
                    || parsed.query().is_some()
                    || parsed.fragment().is_some()
                    || (self.kind == "oidc"
                        && (parsed.host_str() == Some("accounts.google.com")
                            || matches!(issuer.trim_end_matches('/'), DISCORD | STEAM)))
                {
                    return None;
                }
                let auth = match self.token_auth.as_deref() {
                    None => default_auth,
                    Some("client_secret_basic") => AuthType::BasicAuth,
                    Some("client_secret_post") => AuthType::RequestBody,
                    Some(_) => return None,
                };
                Protocol::Oidc {
                    issuer: issuer.to_owned(),
                    credentials: self.credentials(requires_secret)?,
                    auth,
                }
            }
            _ => return None,
        };
        let fallback = match self.kind.as_str() {
            "discord" => "Discord",
            "google" => "Google",
            "steam" => "Steam",
            _ => &self.id,
        };
        let label = clean_name(self.label.as_deref().unwrap_or(fallback))?;
        Some(Provider { label, protocol })
    }

    fn credentials(&self, required: bool) -> Option<Credentials> {
        let id = self
            .client_id
            .as_deref()
            .filter(|value| !value.is_empty() && value.len() <= 512)?;
        let secret = match self.client_secret_env.as_deref() {
            Some(name)
                if name.starts_with("RELAY_")
                    && name.ends_with("_CLIENT_SECRET")
                    && name.bytes().all(|byte| {
                        byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_'
                    }) =>
            {
                let secret = env::var(name)
                    .ok()
                    .filter(|value| !value.is_empty() && value.len() <= 2048)?;
                Some(ClientSecret::new(secret))
            }
            None if !required => None,
            _ => return None,
        };
        Some(Credentials {
            id: ClientId::new(id.to_owned()),
            secret,
        })
    }
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn clean_url(url: &Url) -> bool {
    url.host().is_some() && url.username().is_empty() && url.password().is_none()
}

fn secure_url(url: &Url) -> bool {
    clean_url(url) && url.scheme() == "https"
}

fn public_origin(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    let loopback = url.host_str().is_some_and(|host| {
        host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    (clean_url(&url)
        && (url.scheme() == "https" || (url.scheme() == "http" && loopback))
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Verified {
    pub(super) subject: String,
    pub(super) name: Option<String>,
    pub(super) avatar: Option<String>,
    pub(super) url: Option<String>,
    #[serde(skip)]
    pub(super) steam_nonce: Option<String>,
}

impl Verified {
    fn new(subject: &str) -> Result<Self, Failure> {
        if subject.is_empty() || subject.len() > 255 || subject.chars().any(char::is_control) {
            return Err(Failure::Invalid);
        }
        Ok(Self {
            subject: subject.into(),
            name: None,
            avatar: None,
            url: None,
            steam_nonce: None,
        })
    }
}

fn clean_name(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()
        && name.chars().count() <= 100
        && !name.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        }))
    .then(|| name.to_owned())
}

fn profile_url(value: &str) -> Option<String> {
    let url = Url::parse(value).ok()?;
    (value.len() <= 2048 && secure_url(&url) && url.fragment().is_none()).then(|| url.into())
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Failure {
    Invalid,
    Denied,
    Unavailable,
    Replay,
    ProfileUnavailable,
}

impl Failure {
    pub(super) fn api(self) -> ApiError {
        match self {
            Self::Invalid => ApiError::Invalid("invalid_provider_response"),
            Self::Denied => ApiError::Invalid("authorization_denied"),
            Self::Unavailable => {
                ApiError::Rejected(StatusCode::SERVICE_UNAVAILABLE, "provider_unavailable")
            }
            Self::Replay => ApiError::Invalid("provider_response_replayed"),
            Self::ProfileUnavailable => ApiError::Invalid("provider_profile_unavailable"),
        }
    }
}

pub(super) struct Exchange<'a> {
    pub(super) callback: Url,
    pub(super) state: &'a str,
    pub(super) pkce: &'a str,
    pub(super) nonce: &'a str,
    pub(super) profile: bool,
}

#[derive(Deserialize)]
struct OAuthCallback {
    code: Option<String>,
    error: Option<String>,
    iss: Option<String>,
}

impl Federation {
    pub(super) fn new(origin: Url, providers: BTreeMap<String, Provider>) -> Option<Self> {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let http = Client::builder()
            .timeout(Duration::from_secs(3))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .ok()?;
        Some(Self {
            origin,
            providers,
            http,
            starts: Default::default(),
            #[cfg(test)]
            simulated: None,
        })
    }

    pub(super) async fn authorization_url(
        &self,
        provider: &Provider,
        exchange: Exchange<'_>,
    ) -> Result<Url, Failure> {
        let challenge = PkceCodeChallenge::from_code_verifier_sha256(&PkceCodeVerifier::new(
            exchange.pkce.into(),
        ));
        let state = CsrfToken::new(exchange.state.into());
        let state = move || state;
        match &provider.protocol {
            Protocol::Discord(credentials) => Ok(discord_client(credentials, &exchange.callback)?
                .authorize_url(state)
                .add_scope(Scope::new("identify".into()))
                .set_pkce_challenge(challenge)
                .url()
                .0),
            Protocol::Oidc {
                issuer,
                credentials,
                auth,
            } => {
                oidc::authorization_url(self, issuer, credentials, auth, exchange, state, challenge)
                    .await
            }
            Protocol::Steam => steam::authorization_url(exchange),
        }
    }

    pub(super) async fn verify(
        &self,
        provider: &Provider,
        exchange: Exchange<'_>,
        query: &str,
    ) -> Result<Verified, Failure> {
        if matches!(provider.protocol, Protocol::Steam) {
            return steam::verify(self, exchange, query).await;
        }
        let response: OAuthCallback =
            serde_urlencoded::from_str(query).map_err(|_| Failure::Invalid)?;
        if response
            .iss
            .as_deref()
            .is_some_and(|issuer| issuer != provider.authority())
            || (matches!(provider.protocol, Protocol::Discord(_)) && response.iss.is_none())
        {
            return Err(Failure::Invalid);
        }
        let code = match (response.code, response.error) {
            (Some(code), None) if !code.is_empty() && code.len() <= 2048 => {
                AuthorizationCode::new(code)
            }
            (None, Some(error)) if error == "access_denied" => return Err(Failure::Denied),
            _ => return Err(Failure::Invalid),
        };
        let pkce = PkceCodeVerifier::new(exchange.pkce.into());
        match &provider.protocol {
            Protocol::Discord(credentials) => {
                let token = discord_client(credentials, &exchange.callback)?
                    .exchange_code(code)
                    .set_pkce_verifier(pkce)
                    .request_async(self)
                    .await
                    .map_err(exchange_error)?;
                if token.token_type() != &BasicTokenType::Bearer {
                    return Err(Failure::Invalid);
                }
                self.discord_profile(token.access_token(), exchange.profile)
                    .await
            }
            Protocol::Oidc {
                issuer,
                credentials,
                auth,
            } => {
                oidc::verify(
                    self,
                    issuer,
                    credentials,
                    auth,
                    exchange,
                    code,
                    response.iss.as_deref(),
                )
                .await
            }
            Protocol::Steam => Err(Failure::Invalid),
        }
    }

    async fn request(&self, request: HttpRequest) -> Result<HttpResponse, Failure> {
        #[cfg(test)]
        if let Some(simulated) = self.simulated {
            return simulated(request, &self.origin);
        }
        let (parts, body) = request.into_parts();
        let url = Url::parse(&parts.uri.to_string()).map_err(|_| Failure::Unavailable)?;
        if !secure_url(&url) {
            return Err(Failure::Unavailable);
        }
        let response = self
            .http
            .request(parts.method, url)
            .headers(parts.headers)
            .body(body)
            .send()
            .await
            .map_err(|_| Failure::Unavailable)?;
        if response.status().is_server_error() || response.status() == StatusCode::TOO_MANY_REQUESTS
        {
            return Err(Failure::Unavailable);
        }
        let mut builder = axum::http::Response::builder().status(response.status());
        *builder.headers_mut().ok_or(Failure::Unavailable)? = response.headers().clone();
        builder
            .body(read_response(response).await?)
            .map_err(|_| Failure::Unavailable)
    }

    async fn discord_profile(
        &self,
        token: &AccessToken,
        profile: bool,
    ) -> Result<Verified, Failure> {
        #[derive(Deserialize)]
        struct DiscordUser {
            id: String,
            global_name: Option<String>,
            username: Option<String>,
            avatar: Option<String>,
        }
        let request = axum::http::Request::builder()
            .uri("https://discord.com/api/v10/users/@me")
            .header(
                axum::http::header::AUTHORIZATION,
                format!("Bearer {}", token.secret()),
            )
            .body(Vec::new())
            .map_err(|_| Failure::Invalid)?;
        let response = self.request(request).await?;
        if !response.status().is_success() {
            return Err(Failure::Unavailable);
        }
        let user: DiscordUser =
            serde_json::from_slice(response.body()).map_err(|_| Failure::Invalid)?;
        if !numeric_id(&user.id) {
            return Err(Failure::Invalid);
        }
        let mut verified = Verified::new(&user.id)?;
        if profile {
            verified.name = user
                .global_name
                .as_deref()
                .or(user.username.as_deref())
                .and_then(clean_name);
            verified.avatar = user
                .avatar
                .filter(|avatar| {
                    let hash = avatar.strip_prefix("a_").unwrap_or(avatar);
                    hash.len() == 32 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
                .map(|avatar| {
                    format!(
                        "https://cdn.discordapp.com/avatars/{}/{avatar}.png",
                        user.id
                    )
                });
            verified.url = Some(format!("https://discord.com/users/{}", user.id));
        }
        Ok(verified)
    }
}

impl<'a> oauth2::AsyncHttpClient<'a> for Federation {
    type Error = Failure;
    type Future = Pin<Box<dyn Future<Output = Result<HttpResponse, Failure>> + Send + 'a>>;

    fn call(&'a self, request: HttpRequest) -> Self::Future {
        Box::pin(self.request(request))
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for Failure {}

fn exchange_error<T: oauth2::ErrorResponse + 'static>(
    error: oauth2::RequestTokenError<Failure, T>,
) -> Failure {
    use oauth2::RequestTokenError;
    match error {
        RequestTokenError::Request(error) => error,
        RequestTokenError::ServerResponse(_) | RequestTokenError::Parse(_, _) => Failure::Invalid,
        _ => Failure::Unavailable,
    }
}

fn redirect(callback: &Url) -> Result<RedirectUrl, Failure> {
    RedirectUrl::new(callback.to_string()).map_err(|_| Failure::Invalid)
}

fn discord_client(credentials: &Credentials, callback: &Url) -> Result<OAuthClient, Failure> {
    let mut client = BasicClient::new(credentials.id.clone())
        .set_auth_uri(
            AuthUrl::new("https://discord.com/oauth2/authorize".into())
                .map_err(|_| Failure::Unavailable)?,
        )
        .set_token_uri(
            TokenUrl::new("https://discord.com/api/oauth2/token".into())
                .map_err(|_| Failure::Unavailable)?,
        )
        .set_redirect_uri(redirect(callback)?);
    if let Some(secret) = &credentials.secret {
        client = client.set_client_secret(secret.clone());
    }
    Ok(client)
}

fn numeric_id(value: &str) -> bool {
    !value.starts_with('0')
        && value.bytes().all(|byte| byte.is_ascii_digit())
        && value.parse::<u64>().is_ok()
}

async fn read_response(mut response: reqwest::Response) -> Result<Vec<u8>, Failure> {
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Failure::Unavailable)? {
        if data.len() + chunk.len() > MAX_RESPONSE {
            return Err(Failure::Invalid);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}
