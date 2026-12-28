use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::sync::{Notify, watch};
use uuid::Uuid;

use crate::{
    error::{ApiError, Result},
    identity::Actor,
};

const MAX_CONNECTIONS: usize = 128;
const MAX_PER_USER: usize = 8;

pub(crate) struct Hub {
    state: Mutex<State>,
    stop: watch::Sender<bool>,
}

#[derive(Default)]
struct State {
    next_id: u64,
    connections: HashMap<u64, Peer>,
    rooms: HashMap<Uuid, Room>,
}

struct Peer {
    user: Uuid,
}

#[derive(Default)]
struct Room {
    revision: u64,
    subscribers: HashMap<u64, Subscriber>,
}

struct Subscriber {
    session: Uuid,
    wake: Arc<Notify>,
}

impl Default for Hub {
    fn default() -> Self {
        Self {
            state: Mutex::new(State::default()),
            stop: watch::channel(false).0,
        }
    }
}

impl Hub {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn connect(self: &Arc<Self>, actor: &Actor) -> Result<Connection> {
        let mut state = self.state();
        if *self.stop.borrow() || state.connections.len() >= MAX_CONNECTIONS {
            return Err(ApiError::Busy);
        }
        if state
            .connections
            .values()
            .filter(|peer| peer.user == actor.user_id)
            .count()
            >= MAX_PER_USER
        {
            return Err(ApiError::RateLimited);
        }
        let id = state.next_id;
        state.next_id = id.wrapping_add(1);
        state.connections.insert(
            id,
            Peer {
                user: actor.user_id,
            },
        );
        tracing::debug!(
            connections = state.connections.len(),
            "realtime socket admitted"
        );
        Ok(Connection {
            hub: self.clone(),
            id,
            wake: Arc::new(Notify::new()),
            session: actor.session_id,
        })
    }

    pub(crate) fn shutdown(&self) {
        self.stop.send_replace(true);
    }

    #[cfg(test)]
    pub(crate) fn connection_count(&self) -> usize {
        self.state().connections.len()
    }

    pub(super) fn bump(&self, channel: Uuid) {
        if let Some(room) = self.state().rooms.get_mut(&channel) {
            room.changed();
        }
    }
}

impl Room {
    fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        for subscriber in self.subscribers.values() {
            subscriber.wake.notify_one();
        }
    }
}

pub(super) struct Connection {
    hub: Arc<Hub>,
    id: u64,
    pub(super) wake: Arc<Notify>,
    session: Uuid,
}

impl Connection {
    pub(super) fn shutdown(&self) -> watch::Receiver<bool> {
        self.hub.stop.subscribe()
    }

    pub(super) fn subscribe(&self, channel: Uuid) -> Membership {
        let mut state = self.hub.state();
        let room = state.rooms.entry(channel).or_default();
        room.subscribers.insert(
            self.id,
            Subscriber {
                session: self.session,
                wake: self.wake.clone(),
            },
        );
        room.changed();
        Membership {
            hub: self.hub.clone(),
            channel,
            connection: self.id,
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let mut state = self.hub.state();
        state.connections.remove(&self.id);
        tracing::debug!(
            connections = state.connections.len(),
            "realtime socket released"
        );
    }
}

pub(super) struct Membership {
    hub: Arc<Hub>,
    channel: Uuid,
    connection: u64,
}

impl Membership {
    pub(super) fn revision(&self) -> u64 {
        self.hub
            .state()
            .rooms
            .get(&self.channel)
            .map_or(0, |room| room.revision)
    }

    pub(super) fn sessions(&self) -> Vec<Uuid> {
        self.hub
            .state()
            .rooms
            .get(&self.channel)
            .map_or_else(Vec::new, |room| {
                room.subscribers
                    .values()
                    .map(|subscriber| subscriber.session)
                    .collect()
            })
    }
}

impl Drop for Membership {
    fn drop(&mut self) {
        let mut state = self.hub.state();
        if let Some(room) = state.rooms.get_mut(&self.channel) {
            room.subscribers.remove(&self.connection);
            if room.subscribers.is_empty() {
                state.rooms.remove(&self.channel);
            } else {
                room.changed();
            }
        }
    }
}
