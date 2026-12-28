use std::io::{self, BufRead};

use anyhow::{Context, Result, anyhow};
use relay_client_sdk::{Client, Status};
use relay_protocol::v1::{TextMessage, envelope::Payload};
use tokio::sync::mpsc;
use uuid::Uuid;

#[tokio::main]
async fn main() -> Result<()> {
    let mut arguments = std::env::args().skip(1);
    let endpoint = arguments
        .next()
        .context("usage: relay-chat REALTIME_URL CHANNEL_ID")?;
    let channel: Uuid = arguments
        .next()
        .context("missing channel ID")?
        .parse()
        .context("invalid channel ID")?;
    let token = std::env::var("RELAY_SESSION_TOKEN")
        .context("set RELAY_SESSION_TOKEN to an active account session")?;
    let mut client = Client::start(&endpoint, &token)?;
    let mut status = client.status();
    submit(client.subscribe(channel, None))?;
    submit(client.history(channel, None, 12))?;
    let (input, mut lines) = mpsc::channel(8);
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if input.blocking_send(line).is_err() {
                break;
            }
        }
    });
    println!("Type a message, /history [before], or /quit.");
    loop {
        tokio::select! {
            line = lines.recv() => {
                let Some(line) = line else { break };
                if line == "/quit" { break; }
                if line == "/history" {
                    submit(client.history(channel, None, 12))?;
                } else if let Some(value) = line.strip_prefix("/history ") {
                    match value.trim().parse() {
                        Ok(before) => submit(client.history(channel, Some(before), 12))?,
                        Err(_) => eprintln!("Enter a numeric history cursor."),
                    }
                } else if !line.trim().is_empty()
                    && let Err(error) = submit(client.create(channel, Uuid::new_v4(), line))
                {
                    eprintln!("{error}");
                }
            }
            changed = status.changed() => {
                if changed.is_err() { break; }
                let current = *status.borrow_and_update();
                eprintln!("Connection: {current:?}");
                if matches!(current, Status::AuthenticationRequired | Status::UnsupportedProtocol) {
                    break;
                }
            }
            received = client.recv() => {
                let Some(envelope) = received else { break };
                match envelope.payload {
                    Some(Payload::TextCreated(event)) => {
                        if let Some(message) = event.message { show(message); }
                    }
                    Some(Payload::TextAccepted(event)) => {
                        if let Some(message) = event.message { println!("Accepted #{}", message.sequence); }
                    }
                    Some(Payload::TextHistory(page)) => {
                        for message in page.messages.into_iter().rev() { show(message); }
                        if let Some(before) = page.next_before { println!("Older history: /history {before}"); }
                    }
                    Some(Payload::TextPresence(presence)) => println!("Online in channel: {}", presence.user_ids.len()),
                    Some(Payload::RealtimeError(error)) => eprintln!("Server: {}", error.code),
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

fn submit(result: Result<Uuid, relay_client_sdk::SubmitError>) -> Result<()> {
    result
        .map(|_| ())
        .map_err(|error| anyhow!("could not queue command: {error:?}"))
}

fn show(message: TextMessage) {
    println!(
        "#{} {}: {}",
        message.sequence, message.author_username, message.text
    );
}
