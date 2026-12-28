use std::{net::Ipv4Addr, time::Duration};

use anyhow::{Context, Result, ensure};
use relay_media_server::{MediaNetwork, admission::NodeAuthorizer, server::Sfu};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let port = std::env::var("RELAY_MEDIA_PORT")
        .unwrap_or_else(|_| "8081".into())
        .parse::<u16>()
        .context("invalid RELAY_MEDIA_PORT")?;
    let network = MediaNetwork::from_env()?;
    network.validate()?;
    let sfu = if std::env::var("RELAY_MEDIA_DEV").as_deref() == Ok("1") {
        ensure!(
            network.bind_ip.is_loopback(),
            "standalone voice requires loopback media"
        );
        let token = std::env::var("RELAY_MEDIA_TOKEN")
            .context("set RELAY_MEDIA_TOKEN for standalone development")?;
        Sfu::new(&token, network)?
    } else {
        let origin =
            std::env::var("RELAY_MEDIA_AUTH_ORIGIN").context("set RELAY_MEDIA_AUTH_ORIGIN")?;
        let key = std::env::var("RELAY_MEDIA_NODE_TOKEN").context("set RELAY_MEDIA_NODE_TOKEN")?;
        Sfu::authenticated(NodeAuthorizer::new(&origin, key)?, network)
    };
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    tracing::info!(address = %listener.local_addr()?, "voice signaling listening");
    let metrics = async {
        let mut timer = tokio::time::interval(Duration::from_secs(10));
        loop {
            timer.tick().await;
            let stats = sfu.stats();
            if stats.participants > 0 {
                tracing::info!(?stats, "SFU statistics");
            }
        }
    };
    tokio::select! {
        result = axum::serve(listener, sfu.router()) => result?,
        result = tokio::signal::ctrl_c() => result?,
        () = metrics => {}
    }
    Ok(())
}
