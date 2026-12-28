use axum::http::{Request, header};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{
    Algorithm, DecodingKey, Validation, decode, decode_header,
    jwk::{AlgorithmParameters, EllipticCurve, JwkSet, KeyAlgorithm, KeyOperations, PublicKeyUse},
};
use oauth2::{
    Client, ExtraTokenFields, StandardRevocableToken, StandardTokenResponse,
    basic::{BasicErrorResponse, BasicRevocationErrorResponse, BasicTokenIntrospectionResponse},
};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use time::OffsetDateTime;

use super::{
    AccessToken, AuthType, AuthUrl, AuthorizationCode, BasicTokenType, Credentials, CsrfToken,
    EndpointNotSet, EndpointSet, Exchange, Failure, Federation, GOOGLE, PkceCodeChallenge,
    PkceCodeVerifier, Scope, TokenResponse, TokenUrl, Url, Verified, clean_name, exchange_error,
    profile_url, redirect, secure_url,
};

#[derive(serde::Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: Url,
    token_endpoint: Url,
    jwks_uri: Url,
    userinfo_endpoint: Option<Url>,
    response_types_supported: Vec<String>,
    id_token_signing_alg_values_supported: Vec<String>,
    code_challenge_methods_supported: Option<Vec<String>>,
    #[serde(default)]
    authorization_response_iss_parameter_supported: bool,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct IdTokenFields {
    id_token: String,
}

impl std::fmt::Debug for IdTokenFields {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpenID Connect token fields")
    }
}

impl ExtraTokenFields for IdTokenFields {}

type OidcClient<HasAuth = EndpointNotSet, HasToken = EndpointNotSet> = Client<
    BasicErrorResponse,
    StandardTokenResponse<IdTokenFields, BasicTokenType>,
    BasicTokenIntrospectionResponse,
    StandardRevocableToken,
    BasicRevocationErrorResponse,
    HasAuth,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    HasToken,
>;

pub(super) async fn authorization_url(
    federation: &Federation,
    issuer: &str,
    credentials: &Credentials,
    auth: &AuthType,
    exchange: Exchange<'_>,
    state: impl FnOnce() -> CsrfToken,
    challenge: PkceCodeChallenge,
) -> Result<Url, Failure> {
    let metadata = discover(federation, issuer).await?;
    let client = client(&metadata, credentials, auth, &exchange.callback)?;
    let mut request = client
        .authorize_url(state)
        .set_pkce_challenge(challenge)
        .add_scope(Scope::new("openid".into()))
        .add_extra_param("nonce", exchange.nonce);
    if issuer == GOOGLE {
        request = request.add_extra_param("prompt", "select_account");
    }
    if exchange.profile {
        request = request.add_scope(Scope::new("profile".into()));
    }
    Ok(request.url().0)
}

pub(super) async fn verify(
    federation: &Federation,
    issuer: &str,
    credentials: &Credentials,
    auth: &AuthType,
    exchange: Exchange<'_>,
    code: AuthorizationCode,
    callback_issuer: Option<&str>,
) -> Result<Verified, Failure> {
    let metadata = discover(federation, issuer).await?;
    if metadata.authorization_response_iss_parameter_supported && callback_issuer != Some(issuer) {
        return Err(Failure::Invalid);
    }
    let token = client(&metadata, credentials, auth, &exchange.callback)?
        .exchange_code(code)
        .set_pkce_verifier(PkceCodeVerifier::new(exchange.pkce.into()))
        .request_async(federation)
        .await
        .map_err(exchange_error)?;
    if token.token_type() != &BasicTokenType::Bearer {
        return Err(Failure::Invalid);
    }
    let keys = get_json::<JwkSet>(federation, &metadata.jwks_uri, None).await?;
    let claims = verify_claims(
        &token.extra_fields().id_token,
        &metadata,
        &keys,
        &credentials.id,
        exchange.nonce,
        token.access_token(),
    )?;
    let mut verified = Verified::new(&claims.profile.sub)?;
    if exchange.profile {
        let info = match &metadata.userinfo_endpoint {
            Some(endpoint) => {
                let profile: Option<ClaimsProfile> =
                    get_json(federation, endpoint, Some(token.access_token()))
                        .await
                        .ok();
                if profile
                    .as_ref()
                    .is_some_and(|profile| profile.sub != verified.subject)
                {
                    return Err(Failure::Invalid);
                }
                profile
            }
            None => None,
        };
        let profile = info.as_ref().unwrap_or(&claims.profile);
        verified.name = profile
            .name
            .as_deref()
            .and_then(clean_name)
            .or_else(|| claims.profile.name.as_deref().and_then(clean_name));
        verified.avatar = profile
            .picture
            .as_deref()
            .and_then(profile_url)
            .or_else(|| claims.profile.picture.as_deref().and_then(profile_url));
        verified.url = profile
            .profile
            .as_deref()
            .and_then(profile_url)
            .or_else(|| claims.profile.profile.as_deref().and_then(profile_url));
        if verified.name.is_none() && verified.avatar.is_none() && verified.url.is_none() {
            return Err(Failure::ProfileUnavailable);
        }
    }
    Ok(verified)
}

async fn discover(federation: &Federation, issuer: &str) -> Result<Discovery, Failure> {
    let url = Url::parse(&format!(
        "{}/.well-known/openid-configuration",
        issuer.trim_end_matches('/')
    ))
    .map_err(|_| Failure::Unavailable)?;
    let metadata: Discovery = get_json(federation, &url, None).await?;
    if metadata.issuer != issuer
        || ![
            &metadata.authorization_endpoint,
            &metadata.token_endpoint,
            &metadata.jwks_uri,
        ]
        .into_iter()
        .chain(&metadata.userinfo_endpoint)
        .all(secure_url)
        || !metadata
            .response_types_supported
            .iter()
            .any(|item| item == "code")
        || !metadata
            .id_token_signing_alg_values_supported
            .iter()
            .any(|item| matches!(item.as_str(), "RS256" | "ES256"))
        || metadata
            .code_challenge_methods_supported
            .as_ref()
            .is_some_and(|methods| !methods.iter().any(|item| item == "S256"))
    {
        return Err(Failure::Unavailable);
    }
    Ok(metadata)
}

fn client(
    metadata: &Discovery,
    credentials: &Credentials,
    auth: &AuthType,
    callback: &Url,
) -> Result<OidcClient<EndpointSet, EndpointSet>, Failure> {
    let mut client = OidcClient::new(credentials.id.clone())
        .set_auth_type(auth.clone())
        .set_auth_uri(
            AuthUrl::new(metadata.authorization_endpoint.to_string())
                .map_err(|_| Failure::Unavailable)?,
        )
        .set_token_uri(
            TokenUrl::new(metadata.token_endpoint.to_string()).map_err(|_| Failure::Unavailable)?,
        )
        .set_redirect_uri(redirect(callback)?);
    if let Some(secret) = &credentials.secret {
        client = client.set_client_secret(secret.clone());
    }
    Ok(client)
}

async fn get_json<T: DeserializeOwned>(
    federation: &Federation,
    url: &Url,
    token: Option<&AccessToken>,
) -> Result<T, Failure> {
    let mut builder = Request::get(url.as_str()).header(header::ACCEPT, "application/json");
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {}", token.secret()));
    }
    let response = federation
        .request(builder.body(Vec::new()).map_err(|_| Failure::Unavailable)?)
        .await?;
    if !response.status().is_success() {
        return Err(Failure::Unavailable);
    }
    serde_json::from_slice(response.body()).map_err(|_| Failure::Invalid)
}

#[derive(serde::Deserialize)]
struct ClaimsProfile {
    sub: String,
    name: Option<String>,
    picture: Option<String>,
    profile: Option<String>,
}

#[derive(serde::Deserialize)]
struct IdClaims {
    #[serde(flatten)]
    profile: ClaimsProfile,
    iat: i64,
    nonce: String,
    aud: Audience,
    azp: Option<String>,
    at_hash: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

impl Audience {
    fn is_exclusively(&self, id: &str) -> bool {
        match self {
            Self::One(value) => value == id,
            Self::Many(values) => matches!(values.as_slice(), [value] if value == id),
        }
    }
}

fn verify_claims(
    token: &str,
    metadata: &Discovery,
    keys: &JwkSet,
    client: &oauth2::ClientId,
    nonce: &str,
    access_token: &AccessToken,
) -> Result<IdClaims, Failure> {
    let header = decode_header(token).map_err(|_| Failure::Invalid)?;
    let (algorithm, name) = match header.alg {
        Algorithm::RS256 => (KeyAlgorithm::RS256, "RS256"),
        Algorithm::ES256 => (KeyAlgorithm::ES256, "ES256"),
        _ => return Err(Failure::Invalid),
    };
    if header.crit.is_some()
        || !metadata
            .id_token_signing_alg_values_supported
            .iter()
            .any(|item| item == name)
    {
        return Err(Failure::Invalid);
    }
    let mut candidates = keys.keys.iter().filter(|key| {
        let fits_algorithm = match (&key.algorithm, header.alg) {
            (AlgorithmParameters::RSA(_), Algorithm::RS256) => true,
            (AlgorithmParameters::EllipticCurve(curve), Algorithm::ES256) => {
                curve.curve == EllipticCurve::P256
            }
            _ => false,
        };
        fits_algorithm
            && header
                .kid
                .as_ref()
                .is_none_or(|id| key.common.key_id.as_ref() == Some(id))
            && key
                .common
                .key_algorithm
                .as_ref()
                .is_none_or(|value| *value == algorithm)
            && key
                .common
                .public_key_use
                .as_ref()
                .is_none_or(|usage| *usage == PublicKeyUse::Signature)
            && key
                .common
                .key_operations
                .as_ref()
                .is_none_or(|ops| ops.contains(&KeyOperations::Verify))
    });
    let key = candidates.next().ok_or(Failure::Invalid)?;
    if candidates.next().is_some() {
        return Err(Failure::Invalid);
    }
    let decoded_key = DecodingKey::from_jwk(key).map_err(|_| Failure::Invalid)?;
    let mut validation = Validation::new(header.alg);
    validation.leeway = 0;
    validation.validate_nbf = true;
    validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    if metadata.issuer == GOOGLE {
        validation.set_issuer(&[GOOGLE, "accounts.google.com"]);
    } else {
        validation.set_issuer(&[metadata.issuer.as_str()]);
    }
    validation.set_audience(&[client.as_str()]);
    let claims = decode::<IdClaims>(token, &decoded_key, &validation)
        .map_err(|_| Failure::Invalid)?
        .claims;
    if !claims.aud.is_exclusively(client.as_str())
        || claims
            .azp
            .as_deref()
            .is_some_and(|party| party != client.as_str())
        || claims.iat > OffsetDateTime::now_utc().unix_timestamp() + 60
        || !bool::from(claims.nonce.as_bytes().ct_eq(nonce.as_bytes()))
    {
        return Err(Failure::Invalid);
    }
    if let Some(expected) = &claims.at_hash {
        // RS256 and ES256 both use SHA-256 for the OIDC access token hash.
        let digest = Sha256::digest(access_token.secret().as_bytes());
        let received = URL_SAFE_NO_PAD.encode(&digest[..16]);
        if !bool::from(expected.as_bytes().ct_eq(received.as_bytes())) {
            return Err(Failure::Invalid);
        }
    }
    Ok(claims)
}
