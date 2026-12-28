mod transport;

use std::time::Duration;

use anyhow::{Context, Result};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(5), transport::check())
        .await
        .context("WebRTC startup check timed out")??;
    println!("WebRTC startup check passed. The local audio offer advertises Opus.");
    Ok(())
}
