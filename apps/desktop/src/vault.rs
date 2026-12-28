use anyhow::Result;

pub const AVAILABLE: bool = cfg!(windows);

#[cfg(windows)]
fn entry(scope: &crate::cache::Scope) -> Result<keyring::Entry> {
    let system = directories::ProjectDirs::from("", "", "Relay")
        .map(|dirs| dirs.data_local_dir().to_path_buf());
    let instance = std::env::var_os("RELAY_DATA_DIR")
        .map(std::path::PathBuf::from)
        .or(system);
    let name = format!(
        "Relay|{}|{}|{}",
        instance.map_or_else(String::new, |path| path.to_string_lossy().into_owned()),
        scope.origin,
        scope.account
    );
    Ok(keyring::Entry::new_with_target(
        &name,
        "Relay",
        &scope.account.to_string(),
    )?)
}

pub async fn read(scope: crate::cache::Scope) -> Result<Option<String>> {
    #[cfg(windows)]
    return tokio::task::spawn_blocking(move || match entry(&scope)?.get_password() {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error.into()),
    })
    .await?;
    #[cfg(not(windows))]
    {
        let _ = scope;
        Ok(None)
    }
}

pub async fn save(scope: crate::cache::Scope, token: Option<String>) -> Result<()> {
    #[cfg(windows)]
    return tokio::task::spawn_blocking(move || {
        let entry = entry(&scope)?;
        match token {
            Some(token) => entry.set_password(&token)?,
            None => match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => {}
                Err(error) => return Err(error.into()),
            },
        }
        Ok(())
    })
    .await?;
    #[cfg(not(windows))]
    {
        let _ = (scope, token);
        Ok(())
    }
}
