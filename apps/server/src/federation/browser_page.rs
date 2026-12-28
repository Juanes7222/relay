use axum::{
    Router,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};

use crate::api::App;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/auth/federation/done",
            get(|| async { Page::Finished.response() }),
        )
        .route(
            "/auth/federation/canceled",
            get(|| async { Page::Canceled.response() }),
        )
        .route(
            "/auth/federation/failed",
            get(|| async { Page::Failed.response() }),
        )
        .route(
            "/auth/federation/expired",
            get(|| async { Page::Expired.response() }),
        )
        .route(
            "/auth/federation/browser.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("browser.css"),
                )
            }),
        )
        .route(
            "/auth/federation/browser.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("browser.js"),
                )
            }),
        )
}

const PAIRING_FORM: &str = "<form method='post'>
<label for='code'>Pairing code</label>
<input id='code' name='code' required minlength='12' maxlength='12'
 autocomplete='off' autocapitalize='off' spellcheck='false'>
<button>Continue</button></form>";

const LAUNCH_FORM: &str = "<form id='launch' method='post' hidden>
<input type='hidden' name='code'></form>
<noscript><p>Enable JavaScript for this site, then reopen the browser from Relay.</p></noscript>
<script src='/api/v1/auth/federation/browser.js' defer></script>";

#[derive(Clone, Copy)]
pub(super) enum Page {
    Launching,
    Pairing(&'static str),
    BadPairing,
    Finished,
    Canceled,
    Failed,
    Expired,
}

impl Page {
    pub(super) fn destination(self) -> &'static str {
        match self {
            Self::Finished => "/api/v1/auth/federation/done",
            Self::Canceled => "/api/v1/auth/federation/canceled",
            Self::Failed => "/api/v1/auth/federation/failed",
            _ => "/api/v1/auth/federation/expired",
        }
    }

    pub(super) fn response(self) -> Response {
        let (status, title, message, extra) = match self {
            Self::Launching => (
                StatusCode::OK,
                "Opening your provider",
                "If this page stays open, reopen the browser from the Relay desktop app.",
                LAUNCH_FORM,
            ),
            Self::Pairing(title) => (
                StatusCode::OK,
                title,
                "Enter the pairing code shown in your Relay desktop app.",
                PAIRING_FORM,
            ),
            Self::BadPairing => (
                StatusCode::BAD_REQUEST,
                "Check the pairing code",
                "If your request expired, start again in Relay.",
                PAIRING_FORM,
            ),
            Self::Finished => (
                StatusCode::OK,
                "Return to Relay",
                "Authorization complete. Continue in the Relay desktop app. You can close this tab.",
                "",
            ),
            Self::Canceled => (
                StatusCode::OK,
                "Authorization canceled",
                "Return to the Relay desktop app to try again or choose another provider.",
                "",
            ),
            Self::Failed => (
                StatusCode::OK,
                "Authorization could not be completed",
                "Return to the Relay desktop app to try again or choose another provider.",
                "",
            ),
            Self::Expired => (
                StatusCode::GONE,
                "This request has ended",
                "Start a new request in the Relay desktop app.",
                "",
            ),
        };
        let badge = if matches!(self, Self::Finished) {
            "<span class='check' aria-hidden='true'></span>"
        } else {
            ""
        };
        let body = format!(
            "<!doctype html><html lang='en'><head><meta charset='utf-8'>
<meta name='viewport' content='width=device-width, initial-scale=1'>
<meta name='color-scheme' content='dark'>
<title>{title} · Relay</title>
<link rel='stylesheet' href='/api/v1/auth/federation/browser.css'></head>
<body><main><header><span class='mark' aria-hidden='true'><i></i><i></i><i></i></span>Relay</header>
<section class='status'>{badge}<h1>{title}</h1><p>{message}</p>{extra}</section>
</main></body></html>"
        );
        let mut response = (status, Html(body)).into_response();
        browser_headers(response.headers_mut());
        response
    }
}

pub(super) fn browser_headers(headers: &mut HeaderMap) {
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; style-src 'self'; script-src 'self'; frame-ancestors 'none'; base-uri 'none'",
        ),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
}
