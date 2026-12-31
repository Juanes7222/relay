use std::time::Duration;

use iced::Task;
use relay_client_sdk::{Client, Status};
use relay_protocol::v1::Envelope;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::{Message, cache::Pending};

pub enum Command {
    Select(Option<(Uuid, Option<u64>)>),
    Older(Uuid, u64),
    Send(Pending),
    InvokeSlash {
        channel: Uuid,
        key: Uuid,
        name: String,
        argument: String,
    },
}

#[derive(Clone)]
pub enum Event {
    Status(Status),
    Protocol(Box<Envelope>),
    Submitted { key: Uuid, request: Uuid },
    Deferred { key: Uuid },
    SlashSubmitted { key: Uuid, request: Option<Uuid> },
    CommandFailed,
}

pub fn start(
    generation: u64,
    url: String,
    secret: String,
) -> (mpsc::Sender<Command>, Task<Message>) {
    let (commands, requests) = mpsc::channel(32);
    let (events, incoming) = mpsc::channel(64);
    let stream = futures_util::stream::unfold(incoming, |mut incoming| async {
        incoming.recv().await.map(|event| (event, incoming))
    });
    let task = Task::batch([
        Task::run(stream, move |event| Message::Chat(generation, event)),
        Task::perform(run(url, secret, requests, events), move |()| {
            Message::ChatStopped(generation)
        }),
    ]);
    (commands, task)
}

async fn run(
    url: String,
    secret: String,
    mut commands: mpsc::Receiver<Command>,
    events: mpsc::Sender<Event>,
) {
    let Ok(mut client) = Client::start(&url, &secret) else {
        let _ = events
            .send(Event::Status(Status::UnsupportedProtocol))
            .await;
        return;
    };
    let mut status = client.status();
    let mut selected = None;
    let mut desired = None;
    let mut retry = tokio::time::interval(Duration::from_millis(350));
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        let action = tokio::select! {
            event = client.recv() => match event {
                Some(event) => Some(Event::Protocol(Box::new(event))),
                None => break,
            },
            changed = status.changed() => {
                let latest = *status.borrow_and_update();
                if changed.is_err() { break; }
                Some(Event::Status(latest))
            }
            command = commands.recv() => match command {
                Some(Command::Select(channel)) => {
                    desired = channel;
                    apply_selection(&client, &mut selected, desired);
                    None
                }
                Some(Command::Older(channel, before)) => {
                    client.history(channel, Some(before), 12).err().map(|_| Event::CommandFailed)
                }
                Some(Command::Send(message)) => {
                    Some(match client.create_reply(message.channel, message.key, message.body, message.reply_to) {
                        Ok(request) => Event::Submitted { key: message.key, request },
                        Err(_) => Event::Deferred { key: message.key },
                    })
                }
                Some(Command::InvokeSlash { channel, key, name, argument }) => {
                    Some(Event::SlashSubmitted { key, request: client.invoke_slash(channel, key, name, argument).ok() })
                }
                None => break,
            },
            _ = retry.tick(), if selected != desired => {
                apply_selection(&client, &mut selected, desired);
                None
            }
        };
        if let Some(event) = action
            && events.send(event).await.is_err()
        {
            break;
        }
    }
    let latest = *status.borrow();
    if matches!(
        latest,
        Status::AuthenticationRequired | Status::UnsupportedProtocol
    ) {
        let _ = events.send(Event::Status(latest)).await;
    }
}

fn apply_selection(
    client: &Client,
    selected: &mut Option<(Uuid, Option<u64>)>,
    desired: Option<(Uuid, Option<u64>)>,
) {
    if *selected == desired {
        return;
    }
    if let Some((old, _)) = *selected {
        if client.unsubscribe(old).is_err() {
            return;
        }
        *selected = None;
    }
    if let Some((channel, cursor)) = desired
        && client.subscribe(channel, cursor).is_ok()
    {
        *selected = desired;
        let _ = client.history(channel, None, 12);
    }
}
