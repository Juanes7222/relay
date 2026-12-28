use std::{net::Ipv4Addr, time::Duration};

use anyhow::{Context, Result};
use relay_media_server::{MediaNetwork, server::Sfu};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let token = std::env::var("RELAY_MEDIA_TOKEN").context("set RELAY_MEDIA_TOKEN")?;
    let port = std::env::var("RELAY_MEDIA_PORT")
        .unwrap_or_else(|_| "8081".into())
        .parse::<u16>()
        .context("invalid RELAY_MEDIA_PORT")?;
    let sfu = Sfu::new(&token, MediaNetwork::from_env()?)?;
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
