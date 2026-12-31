//! HTTPS client for Relay's account and community control API.

use std::net::IpAddr;
use std::time::Duration;

pub use reqwest::Method;
use reqwest::Url;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use uuid::Uuid;

const MAX_RESPONSE: usize = 256 * 1024;

pub(crate) fn initialize_tls() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct User {
    pub id: Uuid,
    pub username: String,
    pub display_name: Option<String>,
    pub picture_id: Option<Uuid>,
    pub banner_id: Option<Uuid>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub id: Uuid,
    pub expires_at: i64,
}

#[derive(Deserialize)]
pub struct Login {
    pub user: User,
    pub session: Session,
    pub token: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Sessions {
    pub current: Uuid,
    pub sessions: Vec<Session>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Member,
    Admin,
    Owner,
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Member => "Member",
            Self::Admin => "Administrator",
            Self::Owner => "Owner",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Text,
    Voice,
}

impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Text => "Text",
            Self::Voice => "Voice",
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Community {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub picture_id: Option<Uuid>,
    pub banner_id: Option<Uuid>,
    pub role: Role,
    #[serde(default)]
    pub is_public: bool,
}

#[derive(Clone, Deserialize)]
pub struct PublicCommunity {
    pub id: Uuid,
    pub name: String,
    pub joined: bool,
    pub description: Option<String>,
    pub picture_id: Option<Uuid>,
}

#[derive(Clone, Deserialize)]
pub struct Friend {
    pub id: Uuid,
    pub username: String,
    pub incoming: bool,
    pub accepted: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Channel {
    pub id: Uuid,
    pub community_id: Uuid,
    pub name: String,
    pub kind: Kind,
    pub minimum_role: Role,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Member {
    pub user_id: Uuid,
    pub username: String,
    pub display_name: Option<String>,
    pub picture_id: Option<Uuid>,
    pub role: Role,
}

#[derive(Clone, Deserialize)]
pub struct Invitation {
    pub id: Uuid,
    pub status: String,
    pub expires_at: i64,
    pub token: Option<String>,
}

#[derive(Clone, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<Uuid>,
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum Error {
    #[error("Enter a server origin using HTTPS, or HTTP on loopback.")]
    Origin,
    #[error("The server could not be reached. Check your connection and server address.")]
    Network,
    #[error("The server returned an unreadable response.")]
    Response,
    #[error("The server rejected this request ({status}).")]
    Rejected { status: u16, code: String },
}

impl Error {
    pub fn unauthorized(&self) -> bool {
        matches!(self, Self::Rejected { status: 401, .. })
    }
}

#[derive(Clone)]
pub struct Control {
    base: Url,
    http: reqwest::Client,
}

impl Control {
    pub fn new(origin: &str) -> Result<Self, Error> {
        let base = parse_origin(origin, "http", "https")?;
        initialize_tls();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .map_err(|_| Error::Network)?;
        Ok(Self { base, http })
    }

    pub fn origin(&self) -> &str {
        self.base.as_str()
    }

    pub fn realtime_url(&self) -> String {
        let mut url = self.base.clone();
        let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
        let _ = url.set_scheme(scheme);
        url.set_path("/api/v1/realtime");
        url.into()
    }

    pub fn direct_call_url(&self, community: Uuid, channel: Uuid) -> String {
        let mut url = self.base.clone();
        let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
        let _ = url.set_scheme(scheme);
        url.set_path(&format!(
            "/api/v1/communities/{community}/channels/{channel}/direct-call"
        ));
        url.into()
    }

    pub fn default_voice_origin(&self) -> String {
        let mut url = self.base.clone();
        let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
        let _ = url.set_scheme(scheme);
        if scheme == "ws" {
            let _ = url.set_port(Some(8081));
        }
        url.into()
    }

    pub async fn login(
        &self,
        username: String,
        password: String,
        invitation: Option<String>,
    ) -> Result<Login, Error> {
        let (path, body) = match invitation {
            Some(invitation) => (
                "auth/register",
                serde_json::json!({ "username": username, "password": password, "invitation": invitation }),
            ),
            None => (
                "auth/login",
                serde_json::json!({ "username": username, "password": password }),
            ),
        };
        self.send(Method::POST, path, None, Some(body)).await
    }

    pub async fn send<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> Result<T, Error> {
        let limit = if method == Method::GET && path.starts_with("pictures/") {
            if path.ends_with("/motion") {
                4 * 1024 * 1024
            } else {
                540 * 1024
            }
        } else {
            MAX_RESPONSE
        };
        let endpoint = self
            .base
            .join(&format!("/api/v1/{path}"))
            .map_err(|_| Error::Origin)?;
        let mut request = self.http.request(method, endpoint);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let bytes = read_response(request, limit).await?;
        serde_json::from_slice(if bytes.is_empty() { b"null" } else { &bytes })
            .map_err(|_| Error::Response)
    }

    pub async fn upload_chat_file(
        &self,
        token: &str,
        channel: Uuid,
        key: Uuid,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<relay_protocol::v1::TextMessage, Error> {
        use relay_protocol::control::{
            CHAT_ATTACHMENT_DIGEST, MAX_CHAT_ATTACHMENT_BYTES, chat_attachment_digest,
        };
        if !(1..=MAX_CHAT_ATTACHMENT_BYTES).contains(&bytes.len()) {
            return Err(Error::Rejected {
                status: 413,
                code: "invalid_file_size".into(),
            });
        }
        let (bytes, digest) = tokio::task::spawn_blocking(move || {
            let digest = chat_attachment_digest(&bytes);
            (bytes, digest)
        })
        .await
        .map_err(|_| Error::Response)?;
        let mut endpoint = self
            .base
            .join(&format!("/api/v1/text/{channel}/files"))
            .map_err(|_| Error::Origin)?;
        endpoint
            .query_pairs_mut()
            .append_pair("name", name)
            .append_pair("key", &key.to_string());
        let request = self
            .http
            .post(endpoint)
            .bearer_auth(token)
            .timeout(Duration::from_secs(120))
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .header(CHAT_ATTACHMENT_DIGEST, digest)
            .body(bytes);
        let reply = read_response(request, MAX_RESPONSE).await?;
        serde_json::from_slice(&reply).map_err(|_| Error::Response)
    }

    pub async fn download_chat_file(
        &self,
        token: &str,
        channel: Uuid,
        sequence: u64,
        attachment: &relay_protocol::v1::TextAttachment,
    ) -> Result<Vec<u8>, Error> {
        use relay_protocol::control::{MAX_CHAT_ATTACHMENT_BYTES, chat_attachment_digest};
        let size = usize::try_from(attachment.size).map_err(|_| Error::Response)?;
        if !(1..=MAX_CHAT_ATTACHMENT_BYTES).contains(&size) {
            return Err(Error::Response);
        }
        let endpoint = self
            .base
            .join(&format!("/api/v1/text/{channel}/files/{sequence}"))
            .map_err(|_| Error::Origin)?;
        let request = self
            .http
            .get(endpoint)
            .bearer_auth(token)
            .timeout(Duration::from_secs(120));
        let bytes = read_response(request, size).await?;
        let expected = attachment.sha256.clone();
        tokio::task::spawn_blocking(move || {
            if bytes.len() == size && chat_attachment_digest(&bytes) == expected {
                Ok(bytes)
            } else {
                Err(Error::Response)
            }
        })
        .await
        .map_err(|_| Error::Response)?
    }
}

async fn read_response(request: reqwest::RequestBuilder, limit: usize) -> Result<Vec<u8>, Error> {
    let mut response = request.send().await.map_err(|_| Error::Network)?;
    let status = response.status();
    let limit = if status.is_success() {
        limit
    } else {
        MAX_RESPONSE
    };
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Network)? {
        if bytes.len() + chunk.len() > limit {
            return Err(Error::Response);
        }
        bytes.extend_from_slice(&chunk);
    }
    if !status.is_success() {
        let code = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|body| body.get("error").and_then(Value::as_str).map(str::to_owned))
            .filter(|code| {
                code.len() < 64
                    && code
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
            })
            .unwrap_or_default();
        return Err(Error::Rejected {
            status: status.as_u16(),
            code,
        });
    }
    Ok(bytes)
}

impl Control {
    pub async fn find_user(&self, token: &str, username: &str) -> Result<Option<User>, Error> {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("q", username)
            .finish();
        self.send(
            Method::GET,
            &format!("directory/users?{query}"),
            Some(token),
            None,
        )
        .await
    }

    pub async fn find_communities(
        &self,
        token: &str,
        name: &str,
        after: Option<Uuid>,
    ) -> Result<Page<PublicCommunity>, Error> {
        let query = {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.append_pair("q", name);
            if let Some(after) = after {
                query.append_pair("after", &after.to_string());
            }
            query.finish()
        };
        let path = format!("directory/communities?{query}");
        self.send(Method::GET, &path, Some(token), None).await
    }

    pub async fn pages<T: DeserializeOwned>(
        &self,
        path: &str,
        token: &str,
    ) -> Result<Vec<T>, Error> {
        let mut all = Vec::new();
        let mut after = None;
        for _ in 0..20 {
            let page = match after {
                Some(after) => format!("{path}?after={after}"),
                None => path.to_owned(),
            };
            let page: Page<T> = self.send(Method::GET, &page, Some(token), None).await?;
            all.extend(page.items);
            after = page.next;
            if after.is_none() {
                return Ok(all);
            }
        }
        Err(Error::Response)
    }
}

pub fn voice_room_url(origin: &str, channel: Uuid) -> Result<String, Error> {
    let mut url = parse_origin(origin, "ws", "wss")?;
    url.set_path(&format!("/voice/{channel}"));
    Ok(url.into())
}

fn parse_origin(value: &str, local: &str, secure: &str) -> Result<Url, Error> {
    let url = Url::parse(value.trim()).map_err(|_| Error::Origin)?;
    let loopback = url.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost")
            || host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if (url.scheme() == secure || (url.scheme() == local && loopback))
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
    {
        Ok(url)
    } else {
        Err(Error::Origin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn origins_reject_remote_plaintext_and_embedded_credentials() {
        assert!(Control::new("http://example.com").is_err());
        assert!(Control::new("https://account@example.com").is_err());
        assert!(Control::new("https://example.com/other").is_err());
        let control = Control::new("http://127.0.0.1:8080").unwrap();
        assert_eq!(
            control.realtime_url(),
            "ws://127.0.0.1:8080/api/v1/realtime"
        );
        assert_eq!(control.default_voice_origin(), "ws://127.0.0.1:8081/");
    }
}
