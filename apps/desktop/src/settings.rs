use std::{collections::HashMap, env, path::Path};

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};

use crate::overlay::OverlayPreferences;
use crate::voice_shortcuts::Bindings;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelAlerts {
    #[default]
    All,
    MentionsOnly,
    Muted,
}

impl ChannelAlerts {
    pub fn allows(self, mention: bool) -> bool {
        match self {
            Self::All => true,
            Self::MentionsOnly => mention,
            Self::Muted => false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SettingsStore(pub(crate) SqlitePool);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub dark: bool,
    pub reduce_motion: bool,
    pub scale: u16,
    pub close_to_tray: bool,
    pub notifications: bool,
    pub channel_alerts: HashMap<String, ChannelAlerts>,
    pub push_to_talk: bool,
    pub shortcut: String,
    pub input: String,
    pub output: String,
    pub noise: bool,
    pub echo: bool,
    pub overlay: OverlayPreferences,
    pub voice_shortcuts: Bindings,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            dark: true,
            reduce_motion: false,
            scale: 100,
            close_to_tray: false,
            notifications: false,
            channel_alerts: HashMap::new(),
            push_to_talk: false,
            shortcut: "F8".into(),
            input: "System microphone".into(),
            output: "Current system output".into(),
            noise: true,
            echo: false,
            overlay: OverlayPreferences::default(),
            voice_shortcuts: Bindings::default(),
        }
    }
}

impl SettingsStore {
    pub async fn open() -> Result<Self> {
        if let Some(path) = env::var_os("RELAY_DATA_DIR") {
            anyhow::ensure!(!path.is_empty(), "RELAY_DATA_DIR is empty");
            return Self::open_in(Path::new(&path)).await;
        }
        let name = if cfg!(windows) && option_env!("RELAY_UPDATE_CHANNEL") == Some("experimental") {
            "Relay Experimental"
        } else {
            "Relay"
        };
        let dirs =
            ProjectDirs::from("", "", name).context("could not find the OS data directory")?;
        Self::open_in(dirs.data_local_dir()).await
    }

    pub(crate) async fn open_in(dir: &Path) -> Result<Self> {
        tokio::fs::create_dir_all(dir)
            .await
            .with_context(|| format!("could not create {}", dir.display()))?;

        let options = SqliteConnectOptions::new()
            .filename(dir.join("relay.sqlite3"))
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .context("could not open the local database")?;
        sqlx::migrate!()
            .run(&pool)
            .await
            .context("could not apply local database migrations")?;
        Ok(Self(pool))
    }

    pub async fn dark_mode(&self) -> Result<bool> {
        sqlx::query_scalar("SELECT dark_mode FROM preferences WHERE id = 1")
            .fetch_one(&self.0)
            .await
            .context("could not load the theme")
    }

    pub async fn preferences(&self) -> Result<Preferences> {
        let data: String = sqlx::query_scalar("SELECT preferences FROM desktop_state WHERE id=1")
            .fetch_one(&self.0)
            .await?;
        let mut preferences: Preferences = serde_json::from_str(&data)?;
        if data == "{}" {
            // The original desktop stored the theme in its own table.
            preferences.dark = self.dark_mode().await?;
        }
        Ok(preferences)
    }

    pub async fn save_preferences(&self, preferences: &Preferences) -> Result<()> {
        sqlx::query("UPDATE desktop_state SET preferences=? WHERE id=1")
            .bind(serde_json::to_string(preferences)?)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    #[cfg(test)]
    pub async fn save_dark_mode(&self, enabled: bool) -> Result<()> {
        let result = sqlx::query("UPDATE preferences SET dark_mode = ? WHERE id = 1")
            .bind(enabled)
            .execute(&self.0)
            .await
            .context("could not save the theme")?;
        anyhow::ensure!(result.rows_affected() == 1, "theme preference is missing");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn call_shortcuts_load_defaults_and_keep_rebindings_across_restarts() {
        use crate::voice_shortcuts::{Action, Binding};

        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open_in(dir.path()).await.unwrap();
        sqlx::query("UPDATE desktop_state SET preferences = '{\"dark\":false}' WHERE id = 1")
            .execute(&store.0)
            .await
            .unwrap();
        let mut preferences = store.preferences().await.unwrap();
        assert_eq!(
            preferences.voice_shortcuts.get(Action::Mute).shortcut,
            "Ctrl+M"
        );
        let binding = Binding {
            shortcut: "Ctrl+Alt+K".into(),
            global: true,
        };
        preferences
            .voice_shortcuts
            .set(Action::Mute, binding.clone());
        store.save_preferences(&preferences).await.unwrap();
        store.0.close().await;

        let reopened = SettingsStore::open_in(dir.path()).await.unwrap();
        let preferences = reopened.preferences().await.unwrap();
        assert_eq!(preferences.voice_shortcuts.get(Action::Mute), &binding);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn media_shortcuts_extend_saved_call_shortcuts_and_persist_global_bindings() {
        use crate::voice_shortcuts::{Action, Binding};

        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open_in(dir.path()).await.unwrap();
        sqlx::query("UPDATE desktop_state SET preferences = ? WHERE id = 1")
            .bind(r#"{"voice_shortcuts":{"mute":{"shortcut":"F9","global":true}}}"#)
            .execute(&store.0)
            .await
            .unwrap();
        let mut preferences = store.preferences().await.unwrap();
        let shortcuts = [
            (Action::StopScreenShare, "Ctrl+Alt+S"),
            (Action::ToggleCamera, "Ctrl+Alt+C"),
            (Action::ToggleOverlay, "Ctrl+Alt+O"),
        ];
        for (action, shortcut) in shortcuts {
            let binding = preferences.voice_shortcuts.get(action);
            assert!(binding.shortcut.is_empty());
            assert!(binding.global);
            preferences.voice_shortcuts.set(
                action,
                Binding {
                    shortcut: shortcut.into(),
                    global: true,
                },
            );
        }
        store.save_preferences(&preferences).await.unwrap();
        store.0.close().await;

        let reopened = SettingsStore::open_in(dir.path()).await.unwrap();
        let settings = reopened.preferences().await.unwrap();
        assert_eq!(settings.voice_shortcuts.get(Action::Mute).shortcut, "F9");
        for (action, shortcut) in shortcuts {
            let binding = settings.voice_shortcuts.get(action);
            assert_eq!(binding.shortcut, shortcut);
            assert!(binding.global);
        }
    }

    #[tokio::test]
    async fn theme_persists_across_database_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let settings = SettingsStore::open_in(dir.path()).await.unwrap();
        assert!(!settings.dark_mode().await.unwrap());
        settings.save_dark_mode(true).await.unwrap();
        settings.0.close().await;

        let reopened = SettingsStore::open_in(dir.path()).await.unwrap();
        assert!(reopened.dark_mode().await.unwrap());
        reopened.0.close().await;
    }

    #[tokio::test]
    async fn reduce_motion_defaults_off_and_persists_with_the_theme() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open_in(dir.path()).await.unwrap();
        let mut preferences: Preferences =
            serde_json::from_str(r#"{"dark":true,"scale":115}"#).unwrap();
        assert!(!preferences.reduce_motion);
        preferences.reduce_motion = true;
        store.save_preferences(&preferences).await.unwrap();
        let saved = store.preferences().await.unwrap();
        assert!(saved.reduce_motion);
        assert!(saved.dark);
        assert_eq!(saved.scale, 115);
        store.0.close().await;
    }

    #[tokio::test]
    async fn game_overlay_is_opt_in_and_preferences_survive_a_database_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open_in(dir.path()).await.unwrap();
        let mut preferences: Preferences = serde_json::from_str(r#"{"dark":false}"#).unwrap();
        assert_eq!(preferences.overlay, OverlayPreferences::default());
        preferences.overlay = OverlayPreferences {
            enabled: true,
            corner: crate::overlay::Corner::BottomLeft,
            cameras: true,
        };
        store.save_preferences(&preferences).await.unwrap();
        store.0.close().await;

        let reopened = SettingsStore::open_in(dir.path()).await.unwrap();
        assert_eq!(
            reopened.preferences().await.unwrap().overlay,
            preferences.overlay
        );
        reopened.0.close().await;
    }

    #[tokio::test]
    async fn reports_when_the_data_directory_cannot_be_created() {
        let file = tempfile::NamedTempFile::new().unwrap();

        assert!(SettingsStore::open_in(file.path()).await.is_err());
    }
}
