use ring::{rand::SystemRandom, signature::KeyPair};
use serde_json::json;

use super::*;

const CURRENT: &[u8] = b"original Relay executable";
const NEXT: &[u8] = b"signed replacement executable";

struct Fixture {
    root: tempfile::TempDir,
    config: Config,
    signer: signature::Ed25519KeyPair,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let key = signature::Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let signer = signature::Ed25519KeyPair::from_pkcs8(key.as_ref()).unwrap();
        let config = Config {
            feed: Url::parse("https://example.invalid/manifest.json").unwrap(),
            public_key: signer.public_key().as_ref().try_into().unwrap(),
            channel: "stable",
            installed: Version::new(1, 1, 0),
        };
        let fixture = Self {
            root,
            config,
            signer,
        };
        fs::create_dir(fixture.staging()).unwrap();
        fs::write(fixture.target(), CURRENT).unwrap();
        fs::write(fixture.staging().join(HELPER), CURRENT).unwrap();
        fs::write(fixture.staging().join(PACKAGE), NEXT).unwrap();
        fixture
    }

    fn staging(&self) -> PathBuf {
        self.root.path().join(STAGING)
    }

    fn target(&self) -> PathBuf {
        self.root.path().join(DESKTOP)
    }

    fn manifest(&self, version: &str, channel: &str, expires_at: i64) -> Vec<u8> {
        let signed = serde_json::to_vec(&json!({
            "schema": 1,
            "target": TARGET,
            "channel": channel,
            "version": version,
            "expires_at": expires_at,
            "url": "https://example.invalid/relay-desktop.exe",
            "length": NEXT.len(),
            "sha256": hex::encode(digest::digest(&digest::SHA256, NEXT)),
        }))
        .unwrap();
        serde_json::to_vec(&json!({
            "signed": hex::encode(&signed),
            "signature": hex::encode(self.signer.sign(&signed)),
        }))
        .unwrap()
    }

    fn install(&self, envelope: &[u8]) -> Result<()> {
        fs::write(self.staging().join(MANIFEST), envelope).unwrap();
        install_package(
            self.root.path(),
            &self.staging(),
            &self.staging().join(HELPER),
            &self.config,
        )
    }
}

#[test]
fn signed_newer_package_replaces_only_the_executable() {
    let fixture = Fixture::new();
    let local_db = fixture.root.path().join("relay.sqlite3");
    fs::write(&local_db, b"local data").unwrap();
    fixture
        .install(&fixture.manifest("1.2.0", "stable", unix_now() + 60))
        .unwrap();
    assert_eq!(fs::read(fixture.target()).unwrap(), NEXT);
    assert_eq!(fs::read(local_db).unwrap(), b"local data");
}

#[test]
fn invalid_signature_leaves_the_installed_executable_in_place() {
    let fixture = Fixture::new();
    let envelope = fixture.manifest("1.2.0", "stable", unix_now() + 60);
    let mut tampered: serde_json::Value = serde_json::from_slice(&envelope).unwrap();
    tampered["signature"] = json!("00".repeat(64));
    assert!(
        fixture
            .install(&serde_json::to_vec(&tampered).unwrap())
            .is_err()
    );
    assert_eq!(fs::read(fixture.target()).unwrap(), CURRENT);
}

#[test]
fn changed_or_truncated_package_leaves_the_installed_executable_in_place() {
    let fixture = Fixture::new();
    let envelope = fixture.manifest("1.2.0", "stable", unix_now() + 60);
    for invalid in [&NEXT[..NEXT.len() - 1], &vec![0; NEXT.len()]] {
        fs::write(fixture.staging().join(PACKAGE), invalid).unwrap();
        assert!(fixture.install(&envelope).is_err());
        assert_eq!(fs::read(fixture.target()).unwrap(), CURRENT);
    }
}

#[test]
fn stale_expired_and_wrong_channel_releases_are_rejected() {
    let fixture = Fixture::new();
    let now = unix_now();
    for (version, channel, expires) in [
        ("1.0.0", "stable", now + 60),
        ("1.1.0", "stable", now + 60),
        ("1.2.0", "stable", now),
        ("1.2.0", "experimental", now + 60),
        ("1.2.0-beta.1", "stable", now + 60),
    ] {
        assert!(
            fixture
                .install(&fixture.manifest(version, channel, expires))
                .is_err()
        );
    }
}

#[test]
fn installer_refuses_to_replace_an_executable_that_changed_since_handoff() {
    let fixture = Fixture::new();
    fs::write(fixture.target(), b"other Relay installation").unwrap();
    assert!(
        fixture
            .install(&fixture.manifest("1.2.0", "stable", unix_now() + 60))
            .is_err()
    );
}

#[test]
fn installation_lock_excludes_a_concurrent_installer_or_second_client() {
    let root = tempfile::tempdir().unwrap();
    let first = open_lock(root.path()).unwrap();
    let second = open_lock(root.path()).unwrap();
    first.try_lock().unwrap();
    assert!(matches!(second.try_lock(), Err(TryLockError::WouldBlock)));
    drop(first);
    second.try_lock().unwrap();
}

#[test]
fn exiting_during_a_call_does_not_authorize_installation() {
    let fixture = Fixture::new();
    let updates = Session(Arc::new(Installed {
        _lock: open_lock(fixture.root.path()).unwrap(),
        dir: fixture.root.path().to_owned(),
        config: fixture.config,
        call: watch::channel(true).0,
        apply: AtomicBool::new(false),
    }));
    updates.request_exit(true);
    assert!(!updates.0.apply.load(Ordering::Acquire));
    updates.request_exit(false);
    assert!(updates.0.apply.load(Ordering::Acquire));
}
