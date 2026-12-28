//! Account-scoped voice admission through the control plane.

use std::{net::IpAddr, time::Duration};

use anyhow::{Context, Result, ensure};
use relay_protocol::control::{VoiceAuthorization, VoiceGrant, VoiceGrantCheck};
use reqwest::{Client, StatusCode, Url};
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(2);
const MAX_RESPONSE_BYTES: usize = 4096;

#[derive(Debug, thiserror::Error)]
pub enum AdmissionError {
    #[error("voice access was denied or the credential expired")]
    Denied,
    #[error("voice authorization is temporarily unavailable")]
    Unavailable,
}

struct Control {
    base: Url,
    token: String,
    http: Client,
}

impl Control {
    fn new(base: &str, token: String, private: bool) -> Result<Self> {
        let base = Url::parse(base).context("invalid voice control URL")?;
        let loopback = base.host_str().is_some_and(|name| {
            name == "localhost"
                || name
                    .trim_matches(['[', ']'])
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
        ensure!(
            if private {
                loopback && base.scheme() == "http"
            } else {
                base.scheme() == "https" || (loopback && base.scheme() == "http")
            },
            "invalid transport for the voice control endpoint"
        );
        ensure!(
            base.username().is_empty()
                && base.password().is_none()
                && base.query().is_none()
                && base.fragment().is_none()
                && base.path() == "/",
            "voice control URL must be an origin"
        );
        ensure!(
            token.len() == 43
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "invalid voice control credential"
        );
        crate::transport::initialize_tls();
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .build()?;
        Ok(Self { base, token, http })
    }

    async fn post<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        body: Option<&VoiceGrantCheck>,
    ) -> Result<T, AdmissionError> {
        let url = self
            .base
            .join(path)
            .map_err(|_| AdmissionError::Unavailable)?;
        let mut request = self.http.post(url).bearer_auth(&self.token);
        if let Some(body) = body {
            request = request.json(body);
        }
        let mut response = request
            .send()
            .await
            .map_err(|_| AdmissionError::Unavailable)?;
        match response.status() {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
                return Err(AdmissionError::Denied);
            }
            status if !status.is_success() => return Err(AdmissionError::Unavailable),
            _ => {}
        }
        let mut content = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| AdmissionError::Unavailable)?
        {
            if content.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(AdmissionError::Unavailable);
            }
            content.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&content).map_err(|_| AdmissionError::Unavailable)
    }
}

/// Fetches a fresh grant for each connection attempt using the logged-in account.
pub struct GrantProvider {
    control: Control,
    community: Uuid,
    room: Uuid,
}

impl GrantProvider {
    pub fn new(origin: &str, session_token: String, community: Uuid, room: Uuid) -> Result<Self> {
        Ok(Self {
            control: Control::new(origin, session_token, false)?,
            community,
            room,
        })
    }

    pub async fn issue(&self) -> Result<VoiceGrant, AdmissionError> {
        let grant: VoiceGrant = self
            .control
            .post(
                &format!(
                    "/api/v1/communities/{}/channels/{}/voice-grants",
                    self.community, self.room
                ),
                None,
            )
            .await?;
        if grant.room_id != self.room {
            return Err(AdmissionError::Unavailable);
        }
        Ok(grant)
    }
}

/// Trusted co-located SFU connection to the private control listener.
pub struct NodeAuthorizer(Control);

impl NodeAuthorizer {
    pub fn new(origin: &str, token: String) -> Result<Self> {
        Ok(Self(Control::new(origin, token, true)?))
    }

    pub(crate) async fn claim(
        &self,
        grant: &VoiceGrantCheck,
    ) -> Result<VoiceAuthorization, AdmissionError> {
        self.0.post("/internal/v1/voice/claim", Some(grant)).await
    }

    pub(crate) async fn renew(
        &self,
        grant: &VoiceGrantCheck,
    ) -> Result<VoiceAuthorization, AdmissionError> {
        self.0.post("/internal/v1/voice/renew", Some(grant)).await
    }
}
