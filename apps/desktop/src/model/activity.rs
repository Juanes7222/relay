use std::collections::HashMap;

use relay_protocol::control::{TextActivity, TextActivityRequest};

use super::*;
use crate::settings::ChannelAlerts;

pub(crate) fn mentions_username(body: &str, username: &str) -> bool {
    let name_byte = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    body.match_indices('@').any(|(index, _)| {
        if index > 0
            && (name_byte(body.as_bytes()[index - 1]) || body.as_bytes()[index - 1] == b'@')
        {
            return false;
        }
        let after = &body[index + 1..];
        let end = after.bytes().take_while(|byte| name_byte(*byte)).count();
        (3..=32).contains(&end) && after[..end].eq_ignore_ascii_case(username)
    })
}

#[derive(Default)]
pub struct Activity {
    channels: HashMap<Uuid, TextActivity>,
    pending: HashMap<Uuid, u64>,
    in_flight: bool,
    next_poll: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Alert {
    channel: Uuid,
    mention: bool,
}

impl Activity {
    pub fn counts(&self, channel: Uuid) -> (u32, u32) {
        self.channels.get(&channel).map_or((0, 0), |row| {
            let read = self
                .pending
                .get(&channel)
                .copied()
                .unwrap_or(row.read_through);
            (
                if row.latest_unread > read {
                    row.unread
                } else {
                    0
                },
                if row.latest_mention > read {
                    row.mentions
                } else {
                    0
                },
            )
        })
    }

    pub(super) fn head(&self, channel: Uuid) -> Option<u64> {
        self.channels.get(&channel).map(|row| row.head)
    }

    pub(super) fn mark_read(&mut self, channel: Uuid, through: u64) {
        let confirmed = self
            .channels
            .get(&channel)
            .map_or(0, |row| row.read_through);
        if through > confirmed {
            let pending = self.pending.entry(channel).or_default();
            *pending = (*pending).max(through);
        }
    }

    pub(super) fn retain(&mut self, permitted: impl Fn(Uuid) -> bool) {
        self.channels.retain(|id, _| permitted(*id));
        self.pending.retain(|id, _| permitted(*id));
    }

    fn apply(&mut self, row: TextActivity) -> Option<Alert> {
        let channel = row.channel_id;
        let pending = self.pending.get(&channel).copied().unwrap_or_default();
        if pending <= row.read_through {
            self.pending.remove(&channel);
        }
        let before = self.channels.insert(channel, row)?;
        let cutoff = before.head.max(pending).max(row.read_through);
        (row.latest_unread > cutoff).then_some(Alert {
            channel,
            mention: row.latest_mention > cutoff,
        })
    }
}

impl App {
    fn notification_key(&self, channel: Uuid) -> Option<String> {
        let profile = &self.account.as_ref()?.profile;
        Some(format!("{}:{}:{channel}", profile.origin, profile.user.id))
    }

    pub fn channel_alerts(&self, channel: Uuid) -> ChannelAlerts {
        self.notification_key(channel)
            .and_then(|key| self.prefs.channel_alerts.get(&key).copied())
            .unwrap_or_default()
    }

    pub fn community_activity(&self, community: Uuid) -> (u32, u32) {
        self.account
            .as_ref()
            .and_then(|a| a.catalog.channels.get(&community))
            .into_iter()
            .flatten()
            .map(|channel| self.activity.counts(channel.id))
            .fold((0u32, 0u32), |(unread, mentions), (u, m)| {
                (unread.saturating_add(u), mentions.saturating_add(m))
            })
    }

    pub(super) fn set_channel_alerts(
        &mut self,
        channel: Uuid,
        mode: ChannelAlerts,
    ) -> Task<Message> {
        if !self.has_channel(channel) {
            return Task::none();
        }
        if let Some(key) = self.notification_key(channel) {
            if mode == ChannelAlerts::All {
                self.prefs.channel_alerts.remove(&key);
            } else {
                self.prefs.channel_alerts.insert(key, mode);
            }
            self.prefs_dirty = true;
            return self.save_prefs();
        }
        Task::none()
    }

    fn reading_channel(&self) -> Option<Uuid> {
        self.channel.filter(|_| {
            self.chat_focused
                && !self.hidden
                && !self.minimized
                && self.pane == Pane::Chat
                && self.search.is_none()
                && self.chat.tools.context.is_none()
                && self.chat.loaded_history
                && self.chat.follows_live
        })
    }

    pub(super) fn mark_visible_text_read(&mut self) {
        if let Some(channel) = self.reading_channel()
            && let Some((&sequence, _)) = self.chat.lines.last_key_value()
        {
            self.activity.mark_read(channel, sequence);
        }
    }

    pub(super) fn mark_channel_read(&mut self, channel: Uuid) -> Task<Message> {
        if let Some(head) = self.activity.head(channel) {
            self.activity.mark_read(channel, head);
            self.activity.next_poll = None;
            return self.poll_text_activity();
        }
        Task::none()
    }

    pub(super) fn poll_text_activity(&mut self) -> Task<Message> {
        let Some(account) = self
            .account
            .as_ref()
            .filter(|a| a.verified && a.catalog_ready)
        else {
            return Task::none();
        };
        if self.activity.in_flight
            || self
                .activity
                .next_poll
                .is_some_and(|at| Instant::now() < at)
        {
            return Task::none();
        }
        let request: Vec<_> = account
            .catalog
            .channels
            .values()
            .flatten()
            .filter(|channel| channel.kind == Kind::Text)
            .map(|channel| TextActivityRequest {
                channel_id: channel.id,
                read_through: self.activity.pending.get(&channel.id).copied(),
            })
            .collect();
        if request.is_empty() {
            return Task::none();
        }
        self.activity.in_flight = true;
        let generation = self.generation;
        Task::perform(
            remote::text_activity(account.api.clone(), account.secret.clone(), request),
            move |result| Message::TextActivity(generation, result),
        )
    }

    pub(super) fn apply_text_activity(
        &mut self,
        result: Result<Vec<TextActivity>, Error>,
    ) -> Task<Message> {
        self.activity.in_flight = false;
        let rows = match result {
            Ok(rows) => rows,
            Err(error) if error.unauthorized() => return self.expired(),
            Err(_) => {
                // An older server may lack the activity endpoint. Keep chat available.
                self.activity.next_poll = Some(Instant::now() + Duration::from_secs(20));
                return Task::none();
            }
        };
        self.activity.next_poll = Some(Instant::now() + Duration::from_secs(3));
        let reading = self.reading_channel();
        let mut alerts = Vec::new();
        for row in rows {
            if !self.has_channel(row.channel_id) {
                continue;
            }
            if let Some(alert) = self.activity.apply(row)
                && self.prefs.notifications
                && reading != Some(alert.channel)
                && self.channel_alerts(alert.channel).allows(alert.mention)
            {
                alerts.push(alert);
            }
        }
        let body = match alerts.as_slice() {
            [] => return Task::none(),
            [alert] => {
                let channel = self
                    .account
                    .as_ref()
                    .and_then(|a| a.catalog.channel(alert.channel));
                let Some(channel) = channel else {
                    return Task::none();
                };
                if self
                    .account
                    .as_ref()
                    .is_some_and(|account| account.catalog.is_direct(alert.channel))
                {
                    format!("New direct message from {}.", channel.name)
                } else if alert.mention {
                    format!("You were mentioned in #{}.", channel.name)
                } else {
                    format!("New messages in #{}.", channel.name)
                }
            }
            group => {
                let mentions = group.iter().filter(|alert| alert.mention).count();
                if mentions == 0 {
                    format!("New messages in {} channels.", group.len())
                } else {
                    format!(
                        "New activity in {} channels, with mentions in {mentions}.",
                        group.len()
                    )
                }
            }
        };
        Task::perform(
            async move {
                let _ = tokio::task::spawn_blocking(move || platform::notify(&body)).await;
            },
            |()| Message::Tick,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mention_highlight_matches_exact_handles_with_punctuation_and_case() {
        assert!(mentions_username("Hola, (@RiVeR) 🥾", "river"));
        assert!(!mentions_username(
            "mail@river.com @river_2 @@river",
            "river"
        ));
        assert!(mentions_username("@one @river", "river"));
    }

    fn row(channel: Uuid, head: u64, read: u64, mention: u64) -> TextActivity {
        TextActivity {
            channel_id: channel,
            head,
            read_through: read,
            unread: (head - read) as u32,
            mentions: u32::from(mention > read),
            latest_unread: head,
            latest_mention: mention,
        }
    }

    #[test]
    fn initial_snapshot_has_badges_without_alerting_and_later_mentions_alert_once() {
        let mut state = Activity::default();
        let room = Uuid::new_v4();
        assert_eq!(state.apply(row(room, 7, 0, 0)), None);
        assert_eq!(state.counts(room), (7, 0));
        let next = row(room, 9, 0, 8);
        assert_eq!(
            state.apply(next),
            Some(Alert {
                channel: room,
                mention: true
            })
        );
        assert_eq!(state.apply(next), None);
        assert_eq!(state.counts(room), (9, 1));
    }

    #[test]
    fn visible_read_prevents_stale_alerts_without_clearing_a_message_that_arrived_later() {
        let mut state = Activity::default();
        let room = Uuid::new_v4();
        state.apply(row(room, 1, 0, 0));
        state.mark_read(room, 2);
        state.mark_read(room, 1);
        assert_eq!(state.counts(room), (0, 0));
        assert_eq!(state.apply(row(room, 2, 0, 2)), None);
        assert_eq!(
            state.apply(row(room, 3, 2, 3)),
            Some(Alert {
                channel: room,
                mention: true
            })
        );
        assert_eq!(state.counts(room), (1, 1));
        assert!(state.pending.is_empty());
    }

    #[test]
    fn muted_channels_keep_unread_mentions_and_preference_survives_serialization() {
        let room = Uuid::new_v4();
        let key = format!("https://relay.example/:{}:{room}", Uuid::new_v4());
        let mut prefs = Preferences::default();
        prefs
            .channel_alerts
            .insert(key.clone(), ChannelAlerts::Muted);
        let restored: Preferences =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert!(!restored.channel_alerts[&key].allows(true));
        assert!(!ChannelAlerts::MentionsOnly.allows(false));
        assert!(ChannelAlerts::MentionsOnly.allows(true));
        let mut state = Activity::default();
        state.apply(row(room, 0, 0, 0));
        let alert = state.apply(row(room, 1, 0, 1)).unwrap();
        assert!(!restored.channel_alerts[&key].allows(alert.mention));
        assert_eq!(state.counts(room), (1, 1));
        state.retain(|_| false);
        assert_eq!(state.counts(room), (0, 0));
    }

    #[test]
    fn viewing_older_history_or_an_unfocused_window_keeps_unread_badges() {
        let room = Uuid::new_v4();
        let mut app = App::new(None);
        app.channel = Some(room);
        app.pane = Pane::Chat;
        app.chat.loaded_history = true;
        app.chat.lines.insert(
            3,
            Line {
                id: "new".into(),
                author_id: "another-user".into(),
                author: "mira".into(),
                sequence: 3,
                body: "new message".into(),
                unix_ms: 0,
                revision: 0,
                reply: None,
                command_result: false,
                attachment: None,
            },
        );
        app.activity.apply(row(room, 3, 2, 3));
        app.chat.follows_live = true;
        app.mark_visible_text_read();
        assert_eq!(app.activity.counts(room), (1, 1));
        app.chat_focused = true;
        app.chat.follows_live = false;
        app.mark_visible_text_read();
        assert_eq!(app.activity.counts(room), (1, 1));
        app.chat.follows_live = true;
        app.mark_visible_text_read();
        assert_eq!(app.activity.counts(room), (0, 0));
    }
}
