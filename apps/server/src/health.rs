use std::time::Duration;

use axum::{Router, extract::State, http::StatusCode, routing::get};
use sqlx::PgPool;

pub fn router(pool: PgPool) -> Router {
    Router::new()
        .route("/health/live", get(live))
        .route("/health/ready", get(ready))
        .with_state(pool)
}

async fn live() -> StatusCode {
    StatusCode::NO_CONTENT
}

async fn ready(State(pool): State<PgPool>) -> StatusCode {
    let query = sqlx::query("SELECT 1").execute(&pool);
    match tokio::time::timeout(Duration::from_secs(2), query).await {
        Ok(Ok(_)) => StatusCode::NO_CONTENT,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}

#[cfg(test)]
mod tests {
    use axum::{body::Body, http::Request};
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use tower::ServiceExt;

    use super::*;

    async fn status(app: Router, uri: &str) -> StatusCode {
        let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
        app.oneshot(request).await.unwrap().status()
    }

    #[tokio::test]
    async fn liveness_survives_a_database_failure() {
        let pool = PgPoolOptions::new().connect_lazy_with(PgConnectOptions::new());
        pool.close().await;
        let app = router(pool);

        assert_eq!(
            status(app.clone(), "/health/live").await,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            status(app, "/health/ready").await,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL database via RELAY_DATABASE_URL"]
    async fn migrated_postgres_is_ready() {
        let url = std::env::var("RELAY_DATABASE_URL").unwrap();
        let pool = crate::database::connect(&url).await.unwrap();
        let schema_exists: bool = sqlx::query_scalar("SELECT to_regnamespace('relay') IS NOT NULL")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(schema_exists);
        pool.close().await;

        let reopened = crate::database::connect(&url).await.unwrap();
        assert_eq!(
            status(router(reopened.clone()), "/health/ready").await,
            StatusCode::NO_CONTENT
        );
        reopened.close().await;
    }
}
