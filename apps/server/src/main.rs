mod database;
mod health;

use std::{env, net::Ipv4Addr};

use anyhow::{Context, Result};
use relay_protocol::v1::PROTOCOL_MAJOR;
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let port = match env::var("RELAY_SERVER_PORT") {
        Ok(value) => value
            .parse::<u16>()
            .context("RELAY_SERVER_PORT must be a valid TCP port")?,
        Err(env::VarError::NotPresent) => 8080,
        Err(error) => return Err(error).context("could not read RELAY_SERVER_PORT"),
    };
    let database_url =
        env::var("RELAY_DATABASE_URL").context("set RELAY_DATABASE_URL to a PostgreSQL URL")?;

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .context("could not bind the Relay server to loopback")?;
    let pool = database::connect(&database_url).await?;

    info!(address = %listener.local_addr()?, protocol_major = PROTOCOL_MAJOR, "Relay server listening");
    axum::serve(listener, health::router(pool.clone()))
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("Relay server stopped unexpectedly")?;
    pool.close().await;
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                tokio::select! {
                    result = tokio::signal::ctrl_c() => {
                        if let Err(error) = result {
                            tracing::warn!(%error, "could not listen for Ctrl+C");
                            terminate.recv().await;
                        }
                    }
                    _ = terminate.recv() => {}
                }
                return;
            }
            Err(error) => tracing::warn!(%error, "could not listen for SIGTERM"),
        }
    }
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::warn!(%error, "could not listen for Ctrl+C");
        std::future::pending::<()>().await;
    }
}
