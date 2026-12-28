use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::{TryRng, rngs::SysRng};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::error::{ApiError, Result};

pub(crate) fn new_token() -> Result<(String, [u8; 32])> {
    let mut bytes = [0u8; 32];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| ApiError::Internal)?;
    Ok((URL_SAFE_NO_PAD.encode(bytes), Sha256::digest(bytes).into()))
}

pub(crate) fn token_hash(token: &str) -> Option<[u8; 32]> {
    if token.len() != 43 {
        return None;
    }
    let mut bytes = [0u8; 32];
    (URL_SAFE_NO_PAD.decode_slice(token, &mut bytes).ok()? == bytes.len())
        .then(|| Sha256::digest(bytes).into())
}

pub(crate) struct PasswordWork {
    slots: Arc<Semaphore>,
    attempts: RateLimit,
    pub(crate) dummy_hash: String,
}

#[derive(Default)]
pub(crate) struct RateLimit(Mutex<VecDeque<(Instant, String)>>);

impl RateLimit {
    pub(crate) fn check(&self, key: String) -> Result<()> {
        let now = Instant::now();
        let mut attempts = self.0.lock().map_err(|_| ApiError::Internal)?;
        while attempts
            .front()
            .is_some_and(|(time, _)| now.duration_since(*time) >= Duration::from_secs(60))
        {
            attempts.pop_front();
        }
        if attempts.len() >= 60
            || attempts
                .iter()
                .filter(|(_, previous)| previous == &key)
                .count()
                >= 10
        {
            return Err(ApiError::RateLimited);
        }
        attempts.push_back((now, key));
        Ok(())
    }
}

impl PasswordWork {
    pub(crate) async fn new() -> Result<Self> {
        let mut work = Self {
            slots: Arc::new(Semaphore::new(4)),
            attempts: RateLimit::default(),
            dummy_hash: String::new(),
        };
        work.dummy_hash = work.hash(new_token()?.0).await?;
        Ok(work)
    }

    pub(crate) fn rate_limit(&self, key: String) -> Result<()> {
        self.attempts.check(key)
    }

    pub(crate) async fn hash(&self, password: String) -> Result<String> {
        self.run(move || {
            Argon2::default()
                .hash_password(password.as_bytes())
                .map(|hash| hash.to_string())
                .map_err(|_| ApiError::Internal)
        })
        .await
    }

    pub(crate) async fn verify(&self, password: String, hash: String) -> Result<bool> {
        self.run(move || {
            let hash = PasswordHash::new(&hash).map_err(|_| ApiError::Internal)?;
            Ok(Argon2::default()
                .verify_password(password.as_bytes(), &hash)
                .is_ok())
        })
        .await
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| ApiError::Busy)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            work()
        })
        .await
        .map_err(|_| ApiError::Internal)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_round_trip_uses_only_canonical_256_bit_secrets() {
        let (token, digest) = new_token().unwrap();
        assert_eq!(token_hash(&token), Some(digest));
        assert_ne!(new_token().unwrap().1, digest);
        assert!(token_hash("not-a-token").is_none());
        assert!(token_hash(&"!".repeat(43)).is_none());
    }

    #[tokio::test]
    async fn password_work_limits_repeated_attempts_by_account() {
        let work = PasswordWork::new().await.unwrap();
        for _ in 0..10 {
            work.rate_limit("login/alice".into()).unwrap();
        }
        assert!(matches!(
            work.rate_limit("login/alice".into()),
            Err(ApiError::RateLimited)
        ));
        work.rate_limit("login/bob".into()).unwrap();
    }
}
