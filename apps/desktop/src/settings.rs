use std::{env, path::Path};

use anyhow::{Context, Result};
use directories::ProjectDirs;
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};

#[derive(Debug, Clone)]
pub struct SettingsStore(SqlitePool);

impl SettingsStore {
    pub async fn open() -> Result<Self> {
        if let Some(path) = env::var_os("RELAY_DATA_DIR") {
            anyhow::ensure!(!path.is_empty(), "RELAY_DATA_DIR is empty");
            return Self::open_in(Path::new(&path)).await;
        }
        let dirs =
            ProjectDirs::from("", "", "Relay").context("could not find the OS data directory")?;
        Self::open_in(dirs.data_local_dir()).await
    }

    async fn open_in(dir: &Path) -> Result<Self> {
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
    async fn reports_when_the_data_directory_cannot_be_created() {
        let file = tempfile::NamedTempFile::new().unwrap();

        assert!(SettingsStore::open_in(file.path()).await.is_err());
    }
}
