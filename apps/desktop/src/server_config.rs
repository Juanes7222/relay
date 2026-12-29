use std::{env, io::ErrorKind, path::Path};

use relay_client_sdk::control::Control;
use tokio::{fs::File, io::AsyncReadExt};

const VARIABLE: &str = "RELAY_DESKTOP_SERVER_URL";
const FILE: &str = "relay-server-url.txt";
const MAX_BYTES: usize = 1024;

#[derive(Clone)]
pub(crate) enum ServerConfig {
    Manual,
    Configured(String),
    Invalid(String),
}

impl ServerConfig {
    pub(crate) async fn load() -> Self {
        let installed = env::current_exe().ok().map(|exe| exe.with_file_name(FILE));
        Self::resolve(
            env::var(VARIABLE),
            option_env!("RELAY_DESKTOP_SERVER_URL"),
            installed.as_deref(),
        )
        .await
    }

    async fn resolve(
        value: Result<String, env::VarError>,
        built_in: Option<&str>,
        installed: Option<&Path>,
    ) -> Self {
        match value {
            Ok(value) => return Self::parse(&value, VARIABLE),
            Err(env::VarError::NotUnicode(_)) => {
                return Self::Invalid(format!("{VARIABLE} must contain a UTF-8 server address."));
            }
            Err(env::VarError::NotPresent) => {}
        }
        if let Some(origin) = built_in {
            return Self::parse(origin, "the build-time RELAY_DESKTOP_SERVER_URL");
        }
        let Some(path) = installed else {
            return Self::Manual;
        };
        let file = match File::open(path).await {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Self::Manual,
            Err(_) => return Self::Invalid(format!("Could not read {FILE}.")),
        };
        let mut value = String::new();
        if file
            .take((MAX_BYTES + 1) as u64)
            .read_to_string(&mut value)
            .await
            .is_err()
        {
            return Self::Invalid(format!("Could not read {FILE} as UTF-8."));
        }
        Self::parse(&value, FILE)
    }

    fn parse(value: &str, source: &str) -> Self {
        let origin = value.trim_start_matches('\u{feff}').trim();
        if value.len() <= MAX_BYTES
            && !origin.chars().any(char::is_control)
            && let Ok(control) = Control::new(origin)
        {
            return Self::Configured(control.origin().to_owned());
        }
        Self::Invalid(format!(
            "Set {source} to an HTTPS server origin, or HTTP on loopback."
        ))
    }

    pub(crate) fn allows_session(&self, origin: &str) -> bool {
        match self {
            Self::Manual => true,
            Self::Configured(configured) => configured == origin,
            Self::Invalid(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn process_environment_overrides_built_in_and_installed_origins() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(FILE);
        tokio::fs::write(&path, "https://installed.example")
            .await
            .unwrap();
        let config = ServerConfig::resolve(
            Ok("https://configured.example".into()),
            Some("https://built-in.example"),
            Some(&path),
        )
        .await;
        assert!(config.allows_session("https://configured.example/"));
    }

    #[tokio::test]
    async fn built_in_origin_overrides_the_installed_origin() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(FILE);
        tokio::fs::write(&path, "https://installed.example")
            .await
            .unwrap();
        let config = ServerConfig::resolve(
            Err(env::VarError::NotPresent),
            Some("https://built-in.example"),
            Some(&path),
        )
        .await;
        assert!(config.allows_session("https://built-in.example/"));
        assert!(!config.allows_session("https://installed.example/"));
    }

    #[tokio::test]
    async fn installed_origin_is_used_when_other_configuration_is_unset() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(FILE);
        tokio::fs::write(&path, "\u{feff}https://installed.example\r\n")
            .await
            .unwrap();
        let config = ServerConfig::resolve(Err(env::VarError::NotPresent), None, Some(&path)).await;
        assert!(
            matches!(config, ServerConfig::Configured(origin) if origin == "https://installed.example/")
        );
    }

    #[tokio::test]
    async fn missing_configuration_keeps_manual_setup_available() {
        let root = tempfile::tempdir().unwrap();
        let config = ServerConfig::resolve(
            Err(env::VarError::NotPresent),
            None,
            Some(&root.path().join(FILE)),
        )
        .await;
        assert!(matches!(config, ServerConfig::Manual));
    }

    #[tokio::test]
    async fn invalid_explicit_address_does_not_fall_back_to_the_installed_origin() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(FILE);
        tokio::fs::write(&path, "https://installed.example")
            .await
            .unwrap();
        let config =
            ServerConfig::resolve(Ok("http://remote.example".into()), None, Some(&path)).await;
        assert!(matches!(config, ServerConfig::Invalid(_)));
        assert!(!config.allows_session("https://installed.example/"));
    }
}
