use std::{env, net::Ipv4Addr};

use anyhow::{Context, Result, bail};
use tokio::net::TcpListener;

use crate::credentials::token_hash;

pub(crate) fn database_url() -> Result<String> {
    env::var("RELAY_DATABASE_URL").context("set RELAY_DATABASE_URL to a PostgreSQL URL")
}

pub(crate) struct Listeners {
    pub(crate) public: TcpListener,
    pub(crate) media: Option<(TcpListener, [u8; 32])>,
}

impl Listeners {
    pub(crate) async fn from_env() -> Result<Self> {
        let public = bind(port("RELAY_SERVER_PORT")?.unwrap_or(8080))
            .await
            .context("control listener")?;
        let media_key = optional("RELAY_MEDIA_NODE_TOKEN")?;
        let media = match (port("RELAY_MEDIA_AUTH_PORT")?, media_key) {
            (Some(port), Some(key)) => {
                let key = token_hash(&key).context(
                    "RELAY_MEDIA_NODE_TOKEN must be 32 random bytes encoded as unpadded base64url",
                )?;
                Some((
                    bind(port).await.context("media authorization listener")?,
                    key,
                ))
            }
            (None, None) => None,
            _ => bail!("set RELAY_MEDIA_AUTH_PORT and RELAY_MEDIA_NODE_TOKEN together"),
        };
        Ok(Self { public, media })
    }
}

fn optional(name: &str) -> Result<Option<String>> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(error).with_context(|| format!("could not read {name}")),
    }
}

fn port(name: &str) -> Result<Option<u16>> {
    optional(name)?
        .map(|value| {
            value
                .parse()
                .with_context(|| format!("{name} must be a valid TCP port"))
        })
        .transpose()
}

async fn bind(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await
}
