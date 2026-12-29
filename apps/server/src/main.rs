mod api;
mod communities;
mod config;
mod credentials;
mod database;
mod discovery;
mod domain;
mod error;
mod federation;
mod health;
mod identity;
mod invitations;
mod pictures;
mod realtime;
mod slash;
mod voice;

#[cfg(test)]
mod backend_tests;

use std::env;

use anyhow::{Context, Result, anyhow, bail};
use axum::serve::ListenerExt;
use relay_protocol::v1::PROTOCOL_MAJOR;
use sqlx::PgPool;
use tokio::sync::watch;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let arguments = env::args().skip(1).collect::<Vec<_>>();
    let pool = database::connect(&config::database_url()?).await?;
    let result = match arguments.as_slice() {
        [] => serve(pool.clone()).await,
        [invite] if invite == "invite" => issue_site_invitation(&pool).await,
        [invite, revoke, id] if invite == "invite" && revoke == "revoke" => {
            revoke_site_invitation(&pool, id).await
        }
        _ => bail!("usage: relay-server [invite | invite revoke ID]"),
    };
    pool.close().await;
    result
}

async fn issue_site_invitation(pool: &PgPool) -> Result<()> {
    let mut connection = pool.acquire().await?;
    let invitation = invitations::issue(&mut connection, None, None)
        .await
        .map_err(|_| anyhow!("could not issue a server invitation"))?;
    println!("{}", serde_json::to_string(&invitation)?);
    Ok(())
}

async fn revoke_site_invitation(pool: &PgPool, id: &str) -> Result<()> {
    let id: uuid::Uuid = id.parse().context("expected a server invitation UUID")?;
    let result = sqlx::query(
        "UPDATE relay.invitations SET revoked_at = clock_timestamp()
         WHERE id = $1 AND community_id IS NULL AND redeemed_at IS NULL AND revoked_at IS NULL
           AND expires_at > clock_timestamp()",
    )
    .bind(id)
    .execute(pool)
    .await?;
    if result.rows_affected() == 0 {
        bail!("no active server invitation with that ID");
    }
    Ok(())
}

async fn serve(pool: PgPool) -> Result<()> {
    let config::Listeners { public, media } = config::Listeners::from_env().await?;
    let mut app = api::App::new(pool.clone(), media.as_ref().map(|(_, key)| *key))
        .await
        .map_err(|_| anyhow!("could not initialize password hashing"))?;
    app.turn = voice::TurnIssuer::from_env()?.map(std::sync::Arc::new);
    app.federation = federation::from_env()?.map(std::sync::Arc::new);
    app.legacy_registration = config::flag("RELAY_LEGACY_REGISTRATION", app.federation.is_none())?;
    app.open_federated_registration = config::flag("RELAY_OPEN_FEDERATED_REGISTRATION", false)?;
    if app.open_federated_registration && app.federation.is_none() {
        bail!("open federated registration requires at least one configured identity provider");
    }
    if app.turn.is_some() && media.is_none() {
        bail!("TURN credential issuance requires the media authorization listener");
    }
    let (stop, wait) = watch::channel(false);
    let realtime = app.realtime.clone();
    let signal = tokio::spawn(async move {
        shutdown_signal().await;
        realtime.shutdown();
        stop.send_replace(true);
    });
    let maintenance = tokio::spawn(database::maintenance(pool.clone()));

    info!(address = %public.local_addr()?, protocol_major = PROTOCOL_MAJOR, "Relay server listening");
    let public = axum::serve(
        public.tap_io(tune_public_stream),
        health::router(pool).merge(api::public(app.clone())),
    )
    .with_graceful_shutdown(wait_for_stop(wait.clone()));
    let internal = async {
        if let Some((listener, _)) = media {
            info!(address = %listener.local_addr()?, "media authorization listening");
            axum::serve(listener, voice::internal(app))
                .with_graceful_shutdown(wait_for_stop(wait))
                .await?;
        }
        Ok::<_, std::io::Error>(())
    };
    let result = tokio::try_join!(public, internal);
    signal.abort();
    maintenance.abort();
    result.context("Relay server stopped unexpectedly")?;
    Ok(())
}

async fn wait_for_stop(mut signal: watch::Receiver<bool>) {
    let _ = signal.wait_for(|stopped| *stopped).await;
}

fn tune_public_stream(stream: &mut tokio::net::TcpStream) {
    if let Err(error) = stream.set_nodelay(true) {
        tracing::debug!(%error, "could not disable Nagle on control stream");
    }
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
