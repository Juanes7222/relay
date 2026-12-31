use std::{sync::Arc, time::Instant};

use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, FromRequest, FromRequestParts, MatchedPath, Path, Query, Request, State,
    },
    http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sqlx::PgPool;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::{
    credentials::{PasswordWork, RateLimit},
    error::{ApiError, Result},
};

#[derive(Clone)]
pub(crate) struct App {
    pub(crate) pool: PgPool,
    pub(crate) passwords: Arc<PasswordWork>,
    pub(crate) media_key: Option<[u8; 32]>,
    pub(crate) realtime: Arc<crate::realtime::Hub>,
    pub(crate) direct_calls: Arc<crate::direct_call::Hub>,
    pub(crate) turn: Option<Arc<crate::voice::TurnIssuer>>,
    pub(crate) federation: Option<Arc<crate::federation::Federation>>,
    pub(crate) legacy_registration: bool,
    pub(crate) open_federated_registration: bool,
    pub(crate) discovery_attempts: Arc<RateLimit>,
    requests: Arc<Semaphore>,
    pub(crate) transfers: Arc<Semaphore>,
}

impl App {
    pub(crate) async fn new(pool: PgPool, media_key: Option<[u8; 32]>) -> Result<Self> {
        Ok(Self {
            pool,
            media_key,
            realtime: Arc::new(crate::realtime::Hub::default()),
            direct_calls: Arc::new(crate::direct_call::Hub::default()),
            turn: None,
            federation: None,
            legacy_registration: true,
            open_federated_registration: false,
            discovery_attempts: Arc::default(),
            passwords: Arc::new(PasswordWork::new().await?),
            requests: Arc::new(Semaphore::new(64)),
            transfers: Arc::new(Semaphore::new(4)),
        })
    }
}

pub(crate) fn public(app: App) -> Router {
    Router::new()
        .nest(
            "/api/v1",
            crate::identity::routes()
                .merge(crate::federation::routes())
                .merge(crate::discovery::routes())
                .merge(crate::communities::routes())
                .merge(crate::pictures::routes())
                .merge(crate::slash::routes())
                .merge(crate::voice::routes())
                .merge(crate::direct_call::routes())
                .merge(crate::direct_threads::routes())
                .merge(crate::realtime::routes()),
        )
        .fallback(|| async { ApiError::NotFound })
        .method_not_allowed_fallback(|| async {
            ApiError::Rejected(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed")
        })
        .layer(DefaultBodyLimit::max(8 * 1024))
        .layer(middleware::from_fn_with_state(
            app.clone(),
            observe_and_limit,
        ))
        .with_state(app)
}

pub(crate) async fn observe_and_limit(
    State(app): State<App>,
    request: Request,
    next: Next,
) -> Response {
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned());
    let method = request.method().clone();
    let start = Instant::now();
    let mut response = match app.requests.try_acquire() {
        Ok(_permit) => {
            let seconds = if route.as_deref() == Some("/api/v1/text/{channel}/files") {
                120
            } else {
                10
            };
            match tokio::time::timeout(std::time::Duration::from_secs(seconds), next.run(request))
                .await
            {
                Ok(response) => response,
                Err(_) => ApiError::Busy.into_response(),
            }
        }
        Err(_) => ApiError::Busy.into_response(),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    let status = response.status().as_u16();
    let elapsed_ms = start.elapsed().as_millis();
    if response.status().is_server_error() {
        tracing::warn!(?route, %method, status, elapsed_ms, "control request failed");
    } else {
        tracing::debug!(?route, %method, status, elapsed_ms, "control request");
    }
    response
}

pub(crate) fn bearer(headers: &HeaderMap) -> Result<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let (scheme, token) = values
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .ok_or(ApiError::Unauthorized)?;
    if !scheme.eq_ignore_ascii_case("bearer") || values.next().is_some() {
        return Err(ApiError::Unauthorized);
    }
    Ok(token)
}

pub(crate) struct Body<T>(pub(crate) T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self> {
        let Json(value) = Json::<T>::from_request(request, state)
            .await
            .map_err(|error| ApiError::Rejected(error.status(), "invalid_json"))?;
        Ok(Self(value))
    }
}

pub(crate) struct Ids<T>(pub(crate) T);

impl<T: DeserializeOwned + Send, S: Send + Sync> FromRequestParts<S> for Ids<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self> {
        let Path(value) = Path::<T>::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::Invalid("invalid_id"))?;
        Ok(Self(value))
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct Cursor {
    after: Option<Uuid>,
}

impl<S: Send + Sync> FromRequestParts<S> for Cursor {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self> {
        let Query(value) = Query::<Self>::from_request_parts(parts, state)
            .await
            .map_err(|_| ApiError::Invalid("invalid_cursor"))?;
        Ok(value)
    }
}

impl Cursor {
    pub(crate) fn after(&self) -> Option<Uuid> {
        self.after
    }
}

#[derive(Serialize)]
pub(crate) struct Page<T> {
    items: Vec<T>,
    next: Option<Uuid>,
}

impl<T> Page<T> {
    pub(crate) fn new(mut items: Vec<T>, id: impl Fn(&T) -> Uuid) -> Self {
        let next = if items.len() > 50 {
            items.truncate(50);
            items.last().map(id)
        } else {
            None
        };
        Self { items, next }
    }
}
