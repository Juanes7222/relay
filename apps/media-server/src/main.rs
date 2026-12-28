use std::{future::IntoFuture, net::Ipv4Addr, time::Duration};

use anyhow::{Context, Result, ensure};
use relay_media_server::{MediaNetwork, admission::NodeAuthorizer, server::Sfu};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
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
    let observed = sfu.clone();
    let metrics = tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(10));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            let stats = observed.stats();
            if stats.participants > 0 {
                tracing::info!(?stats, "SFU statistics");
            }
        }
    });
    let stopping = sfu.clone();
    let server = axum::serve(listener, sfu.router())
        .with_graceful_shutdown(async move { stopping.stopping().await })
        .into_future();
    tokio::pin!(server);
    let signal = tokio::select! {
        result = &mut server => {
            metrics.abort();
            return result.context("SFU HTTP server stopped");
        }
        signal = shutdown_signal() => signal,
    };
    metrics.abort();
    sfu.shutdown();
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(&mut server, sfu.drain()).0
    })
    .await
    .context("SFU shutdown timed out")??;
    signal.context("could not listen for the shutdown signal")?;
    Ok(())
}

async fn shutdown_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}
