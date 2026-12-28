use std::{net::IpAddr, time::Duration};

use anyhow::{Context, Result, anyhow};
use sqlx::{
    ConnectOptions, PgPool,
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
};

pub async fn connect(url: &str) -> Result<PgPool> {
    let options = connection_options(url)?;
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_secs(5))
        .max_connections(5)
        .connect_with(options)
        .await
        .context("could not connect to PostgreSQL")?;

    sqlx::migrate!()
        .run(&pool)
        .await
        .context("could not apply PostgreSQL migrations")?;
    Ok(pool)
}

fn connection_options(url: &str) -> Result<PgConnectOptions> {
    let mut options = url
        .parse::<PgConnectOptions>()
        .map_err(|_| anyhow!("invalid PostgreSQL URL in RELAY_DATABASE_URL"))?;
    let host = options.get_host();
    if host != "localhost" && !host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()) {
        options = options.ssl_mode(PgSslMode::VerifyFull);
    }
    // Keep SQLx's migration history in public when the role's matching schema appears.
    Ok(options
        .options([("search_path", "public"), ("statement_timeout", "5000")])
        .disable_statement_logging())
}

pub async fn maintenance(pool: PgPool) {
    let mut timer = tokio::time::interval(Duration::from_secs(60));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        for query in [
            "DELETE FROM relay.voice_grants WHERE expires_at <= now()",
            "DELETE FROM relay.sessions WHERE expires_at <= now()",
            "DELETE FROM relay.invitations WHERE expires_at < now() - interval '30 days'",
            "DELETE FROM relay.federation_attempts WHERE expires_at <= now()",
            "DELETE FROM relay.steam_response_nonces WHERE expires_at <= now()",
        ] {
            if sqlx::query(query).execute(&pool).await.is_err() {
                tracing::warn!("could not prune expired control credentials");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_loopback_database_connections_require_certificate_verification() {
        let options =
            connection_options("postgres://relay@db.example/relay?sslmode=disable").unwrap();

        assert!(matches!(options.get_ssl_mode(), PgSslMode::VerifyFull));
    }

    #[test]
    fn loopback_database_can_run_without_tls() {
        let options =
            connection_options("postgres://relay@127.0.0.1/relay?sslmode=disable").unwrap();

        assert!(matches!(options.get_ssl_mode(), PgSslMode::Disable));
    }

    #[test]
    fn invalid_database_url_errors_omit_credentials() {
        let error = connection_options("postgres://relay:private@bad host/relay").unwrap_err();

        assert_eq!(
            error.to_string(),
            "invalid PostgreSQL URL in RELAY_DATABASE_URL"
        );
    }
}
