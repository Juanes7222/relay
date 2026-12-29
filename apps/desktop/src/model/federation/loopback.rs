use std::net::SocketAddr;

use axum::{
    Router,
    extract::{Path, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use tokio::{net::TcpListener, sync::watch, task::JoinHandle};
use uuid::Uuid;

pub(super) struct BrowserHandoff {
    receipt: watch::Receiver<Option<String>>,
    server: JoinHandle<()>,
}

#[derive(Clone)]
struct Callback {
    expected_host: String,
    key: Uuid,
    receipt: watch::Sender<Option<String>>,
    done: String,
}

impl BrowserHandoff {
    pub(super) fn serve(
        listener: TcpListener,
        address: SocketAddr,
        key: Uuid,
        origin: &str,
    ) -> Self {
        let (sender, receipt) = watch::channel(None);
        let router = Router::new()
            .route("/relay/federation/{key}/{receipt}", get(return_to_relay))
            .with_state(Callback {
                expected_host: address.to_string(),
                key,
                receipt: sender,
                done: format!(
                    "{}/api/v1/auth/federation/done",
                    origin.trim_end_matches('/')
                ),
            });
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Self { receipt, server }
    }

    pub(super) fn receipt(&self) -> Option<String> {
        self.receipt.borrow().clone()
    }
}

impl Drop for BrowserHandoff {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn return_to_relay(
    State(callback): State<Callback>,
    Path((key, receipt)): Path<(Uuid, String)>,
    headers: HeaderMap,
    method: Method,
) -> Response {
    if method != Method::GET
        || headers
            .get(header::HOST)
            .and_then(|host| host.to_str().ok())
            != Some(callback.expected_host.as_str())
        || key != callback.key
        || receipt.len() != 43
        || !receipt
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    callback.receipt.send_if_modified(|current| {
        if current.is_some() {
            return false;
        }
        *current = Some(receipt);
        true
    });
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
        Redirect::to(&callback.done),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    use super::*;

    async fn request(address: SocketAddr, host: &str, key: Uuid, receipt: &str) -> String {
        let mut socket = TcpStream::connect(address).await.unwrap();
        socket
            .write_all(
                format!(
                    "GET /relay/federation/{key}/{receipt} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n",
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).await.unwrap();
        response
    }

    #[tokio::test]
    async fn browser_receipt_reaches_only_the_matching_local_attempt() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let key = Uuid::new_v4();
        let receipt = "A".repeat(43);
        let handoff = BrowserHandoff::serve(listener, address, key, "https://relay.example");

        let wrong_host = request(address, "other.example", key, &receipt).await;
        assert!(wrong_host.starts_with("HTTP/1.1 404"));
        let wrong_key = request(address, &address.to_string(), Uuid::new_v4(), &receipt).await;
        assert!(wrong_key.starts_with("HTTP/1.1 404"));
        assert_eq!(handoff.receipt(), None);

        let browser = request(address, &address.to_string(), key, &receipt).await;
        assert!(browser.starts_with("HTTP/1.1 303"));
        assert!(browser.contains("location: https://relay.example/api/v1/auth/federation/done"));
        assert!(!browser.contains(&receipt));
        assert_eq!(handoff.receipt().as_deref(), Some(receipt.as_str()));
    }
}
