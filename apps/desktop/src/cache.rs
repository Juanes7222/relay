use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use relay_client_sdk::control::{Channel, Community, Session, User};
use relay_protocol::{
    control::DirectThread,
    v1::{TextAttachment, TextMessage, TextReply},
};
use serde::{Deserialize, Serialize};
use sqlx::{Sqlite, Transaction};
use uuid::Uuid;

use crate::settings::SettingsStore;

const CACHE_PER_CHANNEL: i64 = 180;
const CACHE_TOTAL: i64 = 3000;
const OUTGOING_LIMIT: i64 = 100;

#[derive(Clone, Serialize, Deserialize)]
pub struct Profile {
    pub origin: String,
    pub voice_origin: String,
    pub user: User,
    pub session: Session,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<ProfileSetup>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProfileSetup {
    ChooseUsername,
    Customize,
}

impl ProfileSetup {
    pub fn provisional_username(username: &str) -> bool {
        // Browser registration assigns relay_ followed by 24 lowercase UUID hex digits.
        username.split_once('_').is_some_and(|(prefix, suffix)| {
            prefix.eq_ignore_ascii_case("relay")
                && suffix.len() == 24
                && suffix.bytes().all(|c| c.is_ascii_hexdigit())
        })
    }
}

#[derive(Clone, Debug)]
pub struct Scope {
    pub origin: String,
    pub account: Uuid,
}

impl Profile {
    pub fn scope(&self) -> Scope {
        Scope {
            origin: self.origin.clone(),
            account: self.user.id,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Catalog {
    pub communities: Vec<Community>,
    pub channels: HashMap<Uuid, Vec<Channel>>,
    #[serde(default)]
    pub direct_threads: Vec<DirectThread>,
}

impl Catalog {
    pub fn insert_direct_thread(&mut self, thread: DirectThread) {
        self.channels.insert(
            thread.community_id,
            vec![Channel {
                id: thread.id,
                community_id: thread.community_id,
                name: thread.username.clone(),
                kind: relay_client_sdk::control::Kind::Text,
                minimum_role: relay_client_sdk::control::Role::Member,
            }],
        );
        if let Some(previous) = self
            .direct_threads
            .iter_mut()
            .find(|item| item.id == thread.id)
        {
            *previous = thread;
        } else {
            self.direct_threads.push(thread);
            self.direct_threads
                .sort_unstable_by(|left, right| left.username.cmp(&right.username));
        }
    }

    pub fn is_direct(&self, channel: Uuid) -> bool {
        self.direct_threads
            .iter()
            .any(|thread| thread.id == channel)
    }

    pub fn channel(&self, id: Uuid) -> Option<&Channel> {
        self.channels
            .values()
            .flatten()
            .find(|channel| channel.id == id)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Line {
    pub id: String,
    pub author_id: String,
    pub sequence: u64,
    pub author: String,
    pub body: String,
    pub unix_ms: i64,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub reply: Option<TextReply>,
    #[serde(default)]
    pub command_result: bool,
    #[serde(default)]
    pub attachment: Option<TextAttachment>,
}

impl From<TextMessage> for Line {
    fn from(value: TextMessage) -> Self {
        Self {
            id: value.id,
            author_id: value.author_id,
            sequence: value.sequence,
            author: value.author_username,
            body: value.text,
            unix_ms: value.created_at_ms,
            revision: value.revision.unwrap_or_default(),
            reply: value.reply,
            command_result: value.command_result,
            attachment: value.attachment.map(|attachment| *attachment),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Pending {
    pub key: Uuid,
    pub channel: Uuid,
    pub body: String,
    pub reply_to: Option<u64>,
    pub failed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Timeline {
    pub items: Vec<Line>,
    pub cursor: Option<u64>,
}

impl SettingsStore {
    pub async fn restore_profile(&self) -> Result<Option<Profile>> {
        let data: Option<String> =
            sqlx::query_scalar("SELECT profile FROM desktop_state WHERE id=1")
                .fetch_one(&self.0)
                .await?;
        data.map(|data| serde_json::from_str(&data).context("could not read the previous profile"))
            .transpose()
    }

    pub async fn save_profile(&self, profile: Option<&Profile>) -> Result<()> {
        let encoded = profile.map(serde_json::to_string).transpose()?;
        sqlx::query("UPDATE desktop_state SET profile=? WHERE id=1")
            .bind(encoded)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    pub async fn update_profile(&self, profile: &Profile) -> Result<()> {
        // A profile edit must never opt a temporary session into persistent login.
        sqlx::query("UPDATE desktop_state SET profile=? WHERE id=1 AND json_extract(profile, '$.session.id')=?")
            .bind(serde_json::to_string(profile)?)
            .bind(profile.session.id.to_string())
            .execute(&self.0)
            .await?;
        Ok(())
    }

    pub async fn catalog(&self, scope: &Scope) -> Result<Catalog> {
        let data: Option<String> =
            sqlx::query_scalar("SELECT data FROM channel_catalog WHERE origin=? AND account=?")
                .bind(&scope.origin)
                .bind(scope.account.to_string())
                .fetch_optional(&self.0)
                .await?;
        Ok(data
            .map(|data| serde_json::from_str(&data))
            .transpose()?
            .unwrap_or_default())
    }

    pub async fn save_catalog(&self, scope: &Scope, catalog: &Catalog) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let account = scope.account.to_string();
        let visible = catalog
            .channels
            .values()
            .flatten()
            .map(|channel| channel.id.to_string())
            .collect::<HashSet<_>>();
        let stored: Vec<String> = sqlx::query_scalar(
            "SELECT channel FROM text_cursor WHERE origin=?1 AND account=?2
             UNION SELECT channel FROM cached_text WHERE origin=?1 AND account=?2
             UNION SELECT channel FROM outgoing_text WHERE origin=?1 AND account=?2",
        )
        .bind(&scope.origin)
        .bind(&account)
        .fetch_all(&mut *tx)
        .await?;
        for channel in stored {
            if !visible.contains(&channel) {
                forget_channel(&mut tx, scope, &channel).await?;
            }
        }
        sqlx::query("INSERT INTO channel_catalog VALUES(?,?,?) ON CONFLICT DO UPDATE SET data=excluded.data")
            .bind(&scope.origin).bind(account).bind(serde_json::to_string(catalog)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn remove_channel(&self, scope: &Scope, channel: Uuid) -> Result<()> {
        let mut tx = self.0.begin().await?;
        forget_channel(&mut tx, scope, &channel.to_string()).await?;
        let account = scope.account.to_string();
        let data: Option<String> =
            sqlx::query_scalar("SELECT data FROM channel_catalog WHERE origin=? AND account=?")
                .bind(&scope.origin)
                .bind(&account)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(data) = data {
            let mut catalog: Catalog = serde_json::from_str(&data)?;
            for channels in catalog.channels.values_mut() {
                channels.retain(|item| item.id != channel);
            }
            catalog.direct_threads.retain(|thread| thread.id != channel);
            sqlx::query("UPDATE channel_catalog SET data=? WHERE origin=? AND account=?")
                .bind(serde_json::to_string(&catalog)?)
                .bind(&scope.origin)
                .bind(account)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn reset_timeline(&self, scope: &Scope, channel: Uuid) -> Result<()> {
        let mut tx = self.0.begin().await?;
        clear_timeline(&mut tx, scope, &channel.to_string()).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn purge(&self, scope: &Scope) -> Result<()> {
        let mut tx = self.0.begin().await?;
        for query in [
            "DELETE FROM channel_catalog WHERE origin=? AND account=?",
            "DELETE FROM cached_text WHERE origin=? AND account=?",
            "DELETE FROM text_cursor WHERE origin=? AND account=?",
            "DELETE FROM outgoing_text WHERE origin=? AND account=?",
        ] {
            sqlx::query(query)
                .bind(&scope.origin)
                .bind(scope.account.to_string())
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("UPDATE desktop_state SET profile=NULL WHERE id=1")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn timeline(&self, scope: &Scope, channel: Uuid) -> Result<Timeline> {
        let account = scope.account.to_string();
        let channel = channel.to_string();
        // Read both in one snapshot so a concurrent delivery cannot advance the
        // resume cursor past a message missing from this view.
        let rows: Vec<(Option<i64>, Option<String>)> = sqlx::query_as(
            "SELECT checkpoint.sequence, recent.data
             FROM (SELECT (SELECT sequence FROM text_cursor
                           WHERE origin=?1 AND account=?2 AND channel=?3) AS sequence) checkpoint
             LEFT JOIN (SELECT sequence, data FROM cached_text
                        WHERE origin=?1 AND account=?2 AND channel=?3
                        ORDER BY sequence DESC LIMIT 120) recent ON TRUE
             ORDER BY recent.sequence",
        )
        .bind(&scope.origin)
        .bind(account)
        .bind(channel)
        .fetch_all(&self.0)
        .await?;
        let cursor = rows.first().and_then(|row| row.0);
        Ok(Timeline {
            items: rows
                .into_iter()
                .filter_map(|(_, data)| data)
                .map(|data| serde_json::from_str(&data))
                .collect::<Result<_, _>>()?,
            cursor: cursor.map(u64::try_from).transpose()?,
        })
    }

    pub async fn record(
        &self,
        scope: &Scope,
        channel: Uuid,
        lines: Vec<Line>,
        cursor: Option<u64>,
        ack: Option<Uuid>,
    ) -> Result<()> {
        let mut tx = self.0.begin().await?;
        let account = scope.account.to_string();
        let channel = channel.to_string();
        let mut inserted = false;
        for batch in lines.chunks(100) {
            let rows = batch
                .iter()
                .map(|line| -> Result<_> {
                    Ok((i64::try_from(line.sequence)?, serde_json::to_string(line)?))
                })
                .collect::<Result<Vec<_>>>()?;
            let mut query = sqlx::QueryBuilder::new("INSERT INTO cached_text ");
            query.push_values(rows, |mut row, (sequence, data)| {
                row.push_bind(&scope.origin)
                    .push_bind(&account)
                    .push_bind(&channel)
                    .push_bind(sequence)
                    .push_bind(data);
            });
            inserted |= query
                .push(
                    " ON CONFLICT DO UPDATE SET data=excluded.data
                      WHERE coalesce(json_extract(excluded.data, '$.revision'), 0)
                          > coalesce(json_extract(cached_text.data, '$.revision'), 0)",
                )
                .build()
                .execute(&mut *tx)
                .await?
                .rows_affected()
                > 0;
        }
        if let Some(cursor) = cursor {
            sqlx::query("INSERT INTO text_cursor VALUES(?,?,?,?) ON CONFLICT DO UPDATE SET sequence=max(sequence,excluded.sequence)")
                .bind(&scope.origin).bind(&account).bind(&channel).bind(i64::try_from(cursor)?).execute(&mut *tx).await?;
        }
        if let Some(key) = ack {
            sqlx::query(
                "DELETE FROM outgoing_text WHERE origin=? AND account=? AND channel=? AND key=?",
            )
            .bind(&scope.origin)
            .bind(&account)
            .bind(&channel)
            .bind(key.to_string())
            .execute(&mut *tx)
            .await?;
        }
        if inserted {
            sqlx::query("DELETE FROM cached_text WHERE origin=?1 AND account=?2 AND channel=?3 AND sequence IN
                (SELECT sequence FROM cached_text WHERE origin=?1 AND account=?2 AND channel=?3 ORDER BY sequence DESC LIMIT -1 OFFSET ?4)")
                .bind(&scope.origin).bind(&account).bind(channel).bind(CACHE_PER_CHANNEL).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM cached_text WHERE rowid IN (SELECT rowid FROM cached_text WHERE origin=? AND account=? ORDER BY rowid DESC LIMIT -1 OFFSET ?)")
                .bind(&scope.origin).bind(account).bind(CACHE_TOTAL).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn enqueue(&self, scope: &Scope, pending: &Pending) -> Result<()> {
        let result = sqlx::query(
            "INSERT INTO outgoing_text (origin, account, channel, key, body, reply_to)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE
             (SELECT count(*) FROM outgoing_text WHERE origin=?1 AND account=?2) < ?7",
        )
        .bind(&scope.origin)
        .bind(scope.account.to_string())
        .bind(pending.channel.to_string())
        .bind(pending.key.to_string())
        .bind(&pending.body)
        .bind(pending.reply_to.map(i64::try_from).transpose()?)
        .bind(OUTGOING_LIMIT)
        .execute(&self.0)
        .await?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "The pending message queue is full"
        );
        Ok(())
    }

    pub async fn pending(&self, scope: &Scope) -> Result<Vec<Pending>> {
        let entries: Vec<(String, String, String, bool, Option<i64>)> = sqlx::query_as(
            "SELECT key,channel,body,failed,reply_to FROM outgoing_text WHERE origin=? AND account=? ORDER BY rowid",
        ).bind(&scope.origin).bind(scope.account.to_string()).fetch_all(&self.0).await?;
        entries
            .into_iter()
            .map(|(key, channel, body, failed, reply_to)| {
                Ok(Pending {
                    key: key.parse()?,
                    channel: channel.parse()?,
                    body,
                    failed,
                    reply_to: reply_to.map(u64::try_from).transpose()?,
                })
            })
            .collect()
    }

    pub async fn flag_pending(&self, scope: &Scope, key: Uuid, failed: Option<bool>) -> Result<()> {
        let account = scope.account.to_string();
        let key = key.to_string();
        if let Some(failed) = failed {
            sqlx::query("UPDATE outgoing_text SET failed=? WHERE origin=? AND account=? AND key=?")
                .bind(failed)
                .bind(&scope.origin)
                .bind(account)
                .bind(key)
                .execute(&self.0)
                .await?;
        } else {
            sqlx::query("DELETE FROM outgoing_text WHERE origin=? AND account=? AND key=?")
                .bind(&scope.origin)
                .bind(account)
                .bind(key)
                .execute(&self.0)
                .await?;
        }
        Ok(())
    }
}

async fn forget_channel(
    tx: &mut Transaction<'_, Sqlite>,
    scope: &Scope,
    channel: &str,
) -> Result<()> {
    clear_timeline(tx, scope, channel).await?;
    sqlx::query("UPDATE outgoing_text SET failed=1 WHERE origin=? AND account=? AND channel=?")
        .bind(&scope.origin)
        .bind(scope.account.to_string())
        .bind(channel)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn clear_timeline(
    tx: &mut Transaction<'_, Sqlite>,
    scope: &Scope,
    channel: &str,
) -> Result<()> {
    for query in [
        "DELETE FROM cached_text WHERE origin=? AND account=? AND channel=?",
        "DELETE FROM text_cursor WHERE origin=? AND account=? AND channel=?",
    ] {
        sqlx::query(query)
            .bind(&scope.origin)
            .bind(scope.account.to_string())
            .bind(channel)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_threads_keep_one_hidden_channel_and_survive_cache_restore() {
        let mut catalog = Catalog::default();
        let id = Uuid::new_v4();
        let peer_id = Uuid::new_v4();
        let community_id = Uuid::new_v4();
        for username in ["before", "after"] {
            catalog.insert_direct_thread(DirectThread {
                id,
                community_id,
                peer_id,
                username: username.into(),
            });
        }
        let restored: Catalog =
            serde_json::from_str(&serde_json::to_string(&catalog).unwrap()).unwrap();
        assert!(restored.communities.is_empty());
        assert_eq!(restored.direct_threads.len(), 1);
        assert_eq!(restored.channel(id).unwrap().name, "after");
        assert!(restored.is_direct(id));
    }

    fn scope() -> Scope {
        Scope {
            origin: "http://127.0.0.1:8080".into(),
            account: Uuid::new_v4(),
        }
    }

    fn line(sequence: u64) -> Line {
        Line {
            id: Uuid::new_v4().to_string(),
            author_id: Uuid::new_v4().to_string(),
            sequence,
            author: "sample".into(),
            body: "Local test message".into(),
            unix_ms: 0,
            revision: 0,
            reply: None,
            command_result: false,
            attachment: None,
        }
    }

    #[tokio::test]
    async fn identity_edits_only_update_the_remembered_session() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open_in(dir.path()).await.unwrap();
        let mut profile: Profile = serde_json::from_value(serde_json::json!({
            "origin":"https://example.org", "voice_origin":"wss://example.org",
            "user":{"id":Uuid::new_v4(), "username":"old"},
            "session":{"id":Uuid::new_v4(), "expires_at":900}
        }))
        .unwrap();
        store.update_profile(&profile).await.unwrap();
        assert!(store.restore_profile().await.unwrap().is_none());
        store.save_profile(Some(&profile)).await.unwrap();
        profile.user.username = "updated".into();
        profile.user.picture_id = Some(Uuid::new_v4());
        store.update_profile(&profile).await.unwrap();
        profile.session.id = Uuid::new_v4();
        profile.user.username = "unrelated".into();
        store.update_profile(&profile).await.unwrap();
        let saved = store.restore_profile().await.unwrap().unwrap();
        assert_eq!(saved.user.username, "updated");
        assert_eq!(saved.user.picture_id, profile.user.picture_id);
    }

    #[tokio::test]
    async fn outbox_survives_restart_and_acknowledgement_is_scoped_and_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let first = scope();
        let second = scope();
        let channel = Uuid::new_v4();
        let pending = Pending {
            key: Uuid::new_v4(),
            channel,
            body: "Queued while disconnected".into(),
            reply_to: Some(1),
            failed: false,
        };
        let store = SettingsStore::open_in(dir.path()).await.unwrap();
        store.enqueue(&first, &pending).await.unwrap();
        store.enqueue(&second, &pending).await.unwrap();
        store.0.close().await;
        let store = SettingsStore::open_in(dir.path()).await.unwrap();
        assert_eq!(store.pending(&first).await.unwrap()[0].key, pending.key);
        assert_eq!(store.pending(&first).await.unwrap()[0].reply_to, Some(1));
        assert!(
            store
                .record(
                    &first,
                    channel,
                    vec![line(1)],
                    Some(u64::MAX),
                    Some(pending.key)
                )
                .await
                .is_err()
        );
        assert_eq!(store.pending(&first).await.unwrap().len(), 1);
        assert!(
            store
                .timeline(&first, channel)
                .await
                .unwrap()
                .items
                .is_empty()
        );
        store
            .record(&first, channel, vec![line(1)], Some(1), Some(pending.key))
            .await
            .unwrap();
        assert!(store.pending(&first).await.unwrap().is_empty());
        assert_eq!(
            store.timeline(&first, channel).await.unwrap().cursor,
            Some(1)
        );
        assert!(
            store
                .timeline(&second, channel)
                .await
                .unwrap()
                .items
                .is_empty()
        );
        assert_eq!(store.pending(&second).await.unwrap()[0].key, pending.key);
        store.purge(&first).await.unwrap();
        assert_eq!(store.pending(&second).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_older_history_page_cannot_overwrite_an_edited_message_in_cache() {
        let dir = tempfile::tempdir().unwrap();
        let scope = scope();
        let channel = Uuid::new_v4();
        let store = SettingsStore::open_in(dir.path()).await.unwrap();
        let original = line(1);
        let mut edited = original.clone();
        edited.revision = 1;
        edited.body = "Edited".into();
        store
            .record(&scope, channel, vec![original.clone()], Some(1), None)
            .await
            .unwrap();
        store
            .record(&scope, channel, vec![edited], None, None)
            .await
            .unwrap();
        store
            .record(&scope, channel, vec![original], Some(1), None)
            .await
            .unwrap();
        let timeline = store.timeline(&scope, channel).await.unwrap();
        assert_eq!(timeline.items.len(), 1);
        assert_eq!(timeline.items[0].body, "Edited");
        assert_eq!(timeline.items[0].revision, 1);
        assert_eq!(timeline.cursor, Some(1));
    }

    #[tokio::test]
    async fn account_eviction_keeps_other_accounts_and_independent_cursors() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open_in(dir.path()).await.unwrap();
        let first = scope();
        let second = scope();
        let channel = Uuid::new_v4();
        store
            .record(&second, channel, vec![line(1)], None, None)
            .await
            .unwrap();
        store
            .record(&first, channel, vec![line(1)], Some(1), None)
            .await
            .unwrap();
        for _ in 0..20 {
            store
                .record(
                    &first,
                    Uuid::new_v4(),
                    (1..=150).map(line).collect(),
                    None,
                    None,
                )
                .await
                .unwrap();
        }
        let evicted = store.timeline(&first, channel).await.unwrap();
        assert!(evicted.items.is_empty());
        assert_eq!(evicted.cursor, Some(1));
        let other = store.timeline(&second, channel).await.unwrap();
        assert_eq!(other.items.len(), 1);
        assert_eq!(other.cursor, None);
        store
            .record(
                &first,
                channel,
                (2..=151).map(line).collect(),
                Some(151),
                None,
            )
            .await
            .unwrap();
        store
            .record(&first, channel, vec![line(151)], Some(140), None)
            .await
            .unwrap();
        let recent = store.timeline(&first, channel).await.unwrap();
        assert_eq!(recent.cursor, Some(151));
        assert_eq!(
            recent
                .items
                .iter()
                .map(|line| line.sequence)
                .collect::<Vec<_>>(),
            (32..=151).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn history_is_bounded_and_access_loss_clears_history_and_blocks_pending_items() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open_in(dir.path()).await.unwrap();
        let first = scope();
        let channel = Uuid::new_v4();
        let pending = Pending {
            key: Uuid::new_v4(),
            channel,
            body: "Pending message".into(),
            reply_to: None,
            failed: false,
        };
        store.enqueue(&first, &pending).await.unwrap();
        store
            .record(
                &first,
                channel,
                (1..=200).map(line).collect(),
                Some(200),
                None,
            )
            .await
            .unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM cached_text")
            .fetch_one(&store.0)
            .await
            .unwrap();
        assert_eq!(count, CACHE_PER_CHANNEL);
        store.reset_timeline(&first, channel).await.unwrap();
        assert!(!store.pending(&first).await.unwrap()[0].failed);
        store
            .record(&first, channel, vec![line(1)], Some(1), None)
            .await
            .unwrap();
        store
            .save_catalog(&first, &Catalog::default())
            .await
            .unwrap();
        let cleared = store.timeline(&first, channel).await.unwrap();
        assert!(cleared.items.is_empty() && cleared.cursor.is_none());
        assert!(store.pending(&first).await.unwrap()[0].failed);
    }
}
