use std::{
    env,
    ffi::OsStr,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use futures_util::{Stream, stream};
use reqwest::{Client, Url};
use ring::{digest, signature};
use semver::Version;
use serde::Deserialize;
use tokio::{io::AsyncWriteExt, sync::watch};

const DESKTOP: &str = "relay-desktop.exe";
const INSTALL_MARKER: &str = "relay-installation";
const INSTALL_LOCK: &str = "relay-desktop.lock";
const STAGING: &str = ".relay-update";
const HELPER: &str = "relay-update.exe";
const APPLY: &str = "--relay-apply-update";
const MANIFEST: &str = "manifest.json";
const MANIFEST_PARTIAL: &str = "manifest.partial";
const PACKAGE: &str = "relay-desktop.next";
const PACKAGE_PARTIAL: &str = "package.partial";
const TARGET: &str = "x86_64-pc-windows-msvc";
const MAX_MANIFEST: usize = 16 * 1024;
const MAX_PACKAGE: u64 = 256 * 1024 * 1024;
const DOWNLOAD_BYTES_PER_SECOND: f64 = 2.0 * 1024.0 * 1024.0;
const ERROR_SHARING_VIOLATION: i32 = 32;

#[derive(Clone, Debug)]
pub enum Status {
    Disabled,
    Checking,
    Current,
    Ready(Version),
    Unavailable,
}

#[derive(Clone)]
pub struct Session(Arc<Installed>);

struct Installed {
    dir: PathBuf,
    config: Config,
    call: watch::Sender<bool>,
    apply: AtomicBool,
    _lock: File,
}

struct Config {
    feed: Url,
    public_key: [u8; 32],
    channel: &'static str,
    installed: Version,
}

#[derive(Deserialize)]
struct SignedManifest {
    signed: String,
    signature: String,
}

#[derive(Deserialize)]
struct Release {
    schema: u32,
    target: String,
    channel: String,
    version: String,
    expires_at: i64,
    url: String,
    length: u64,
    sha256: String,
}

impl Session {
    pub fn open() -> Result<Option<Self>> {
        let exe = env::current_exe()?;
        if exe.file_name() != Some(OsStr::new(DESKTOP)) {
            return Ok(None);
        }
        let Some(dir) = exe.parent().filter(|dir| is_installation(dir)) else {
            return Ok(None);
        };
        let Some(config) = Config::build()? else {
            return Ok(None);
        };
        let lock = open_lock(dir)?;
        lock.try_lock()
            .context("Relay is already running or updating")?;
        let _ = fs::remove_file(dir.join(STAGING).join(HELPER));
        Ok(Some(Self(Arc::new(Installed {
            dir: dir.to_owned(),
            config,
            call: watch::channel(false).0,
            apply: AtomicBool::new(false),
            _lock: lock,
        }))))
    }

    pub fn set_call_active(&self, active: bool) {
        self.0.call.send_if_modified(|previous| {
            let changed = *previous != active;
            *previous = active;
            changed
        });
    }

    pub fn statuses(&self) -> impl Stream<Item = Status> + use<> {
        let installed = self.0.clone();
        let calls = installed.call.subscribe();
        stream::unfold(
            (installed, calls, Duration::from_secs(10)),
            |(installed, mut calls, delay)| async move {
                tokio::time::sleep(delay).await;
                let status = loop {
                    calls.wait_for(|active| !*active).await.ok()?;
                    let result = tokio::select! {
                        biased;
                        _ = calls.wait_for(|active| *active) => continue,
                        result = installed.check_or_cached() => result,
                    };
                    break match result {
                        Ok(Some(version)) => Status::Ready(version),
                        Ok(None) => Status::Current,
                        Err(error) => {
                            eprintln!("Relay update check: {error:#}");
                            Status::Unavailable
                        }
                    };
                };
                let delay = if matches!(status, Status::Unavailable) {
                    Duration::from_mins(15)
                } else {
                    Duration::from_hours(6)
                };
                Some((status, (installed, calls, delay)))
            },
        )
    }

    pub fn request_exit(&self, call_active: bool) {
        self.0.apply.store(!call_active, Ordering::Release);
    }

    pub fn apply_on_exit(&self) {
        let staging = self.0.dir.join(STAGING);
        if self.0.apply.load(Ordering::Acquire)
            && staging.join(MANIFEST).is_file()
            && staging.join(PACKAGE).is_file()
            && let Err(error) = self.0.start_helper()
        {
            eprintln!("Relay update handoff: {error:#}");
        }
    }
}

impl Config {
    fn build() -> Result<Option<Self>> {
        let (Some(feed), Some(key), Some(channel)) = (
            option_env!("RELAY_UPDATE_FEED"),
            option_env!("RELAY_UPDATE_PUBLIC_KEY"),
            option_env!("RELAY_UPDATE_CHANNEL"),
        ) else {
            return Ok(None);
        };
        ensure!(
            matches!(channel, "stable" | "experimental"),
            "invalid update channel"
        );
        let mut public_key = [0; 32];
        hex::decode_to_slice(key, &mut public_key).context("invalid update public key")?;
        Ok(Some(Self {
            feed: https_url(feed)?,
            public_key,
            channel,
            installed: Version::parse(env!("CARGO_PKG_VERSION"))?,
        }))
    }

    fn verify(&self, envelope: &[u8], now: i64) -> Result<(Version, Release)> {
        ensure!(
            envelope.len() <= MAX_MANIFEST,
            "update manifest is too large"
        );
        let envelope: SignedManifest = serde_json::from_slice(envelope)?;
        let signed = hex::decode(envelope.signed)?;
        let signature = hex::decode(envelope.signature)?;
        signature::UnparsedPublicKey::new(&signature::ED25519, self.public_key)
            .verify(&signed, &signature)
            .map_err(|_| anyhow::anyhow!("invalid update signature"))?;
        let release: Release = serde_json::from_slice(&signed)?;
        ensure!(release.schema == 1, "unsupported update manifest schema");
        ensure!(
            release.target == TARGET && release.channel == self.channel,
            "update is for another target or channel"
        );
        ensure!(now < release.expires_at, "update manifest expired");
        ensure!(
            (1..=MAX_PACKAGE).contains(&release.length),
            "invalid update package length"
        );
        let version = Version::parse(&release.version)?;
        ensure!(
            self.channel != "stable" || version.pre.is_empty(),
            "prerelease on the stable channel"
        );
        Ok((version, release))
    }
}

impl Installed {
    async fn check_or_cached(&self) -> Result<Option<Version>> {
        let result = self.check().await;
        if result.as_ref().is_ok_and(Option::is_some) {
            return result;
        }
        let staging = self.dir.join(STAGING);
        if let Ok(envelope) = read_manifest(&staging.join(MANIFEST))
            && let Ok((version, release)) = self.config.verify(&envelope, unix_now())
            && version.cmp_precedence(&self.config.installed).is_gt()
            && let Ok(expected) = release.checksum()
            && tokio::task::spawn_blocking(move || {
                check_digest_file(&staging.join(PACKAGE), release.length, &expected).is_ok()
            })
            .await?
        {
            return Ok(Some(version));
        }
        result
    }

    async fn check(&self) -> Result<Option<Version>> {
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        }
        let http = Client::builder()
            .https_only(true)
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(20))
            .timeout(Duration::from_mins(10))
            .build()?;
        let mut response = http
            .get(self.config.feed.clone())
            .send()
            .await?
            .error_for_status()?;
        let mut envelope = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                envelope.len() + chunk.len() <= MAX_MANIFEST,
                "update manifest is too large"
            );
            envelope.extend_from_slice(&chunk);
        }
        let (version, release) = self.config.verify(&envelope, unix_now())?;
        if !version.cmp_precedence(&self.config.installed).is_gt() {
            return Ok(None);
        }

        let staging = self.dir.join(STAGING);
        tokio::fs::create_dir_all(&staging).await?;
        let package = staging.join(PACKAGE);
        let expected = release.checksum()?;
        let length = release.length;
        let cached = tokio::task::spawn_blocking(move || {
            check_digest_file(&package, length, &expected).is_ok()
        })
        .await?;
        if !cached {
            download(&http, &staging, &release, &expected).await?;
        }
        let partial = staging.join(MANIFEST_PARTIAL);
        let mut manifest = tokio::fs::File::create(&partial).await?;
        manifest.write_all(&envelope).await?;
        manifest.sync_all().await?;
        drop(manifest);
        tokio::fs::rename(partial, staging.join(MANIFEST)).await?;
        Ok(Some(version))
    }

    fn start_helper(&self) -> Result<()> {
        let helper = self.dir.join(STAGING).join(HELPER);
        fs::copy(env::current_exe()?, &helper)?;
        Command::new(helper).arg(APPLY).spawn()?;
        Ok(())
    }
}

impl Release {
    fn checksum(&self) -> Result<[u8; 32]> {
        let mut checksum = [0; 32];
        hex::decode_to_slice(&self.sha256, &mut checksum).context("invalid update checksum")?;
        Ok(checksum)
    }
}

async fn download(
    http: &Client,
    staging: &Path,
    release: &Release,
    expected: &[u8; 32],
) -> Result<()> {
    let mut response = http
        .get(https_url(&release.url)?)
        .send()
        .await?
        .error_for_status()?;
    let partial = staging.join(PACKAGE_PARTIAL);
    let mut file = tokio::fs::File::create(&partial).await?;
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut received = 0;
    let started = Instant::now();
    while let Some(chunk) = response.chunk().await? {
        received += chunk.len() as u64;
        ensure!(
            received <= release.length,
            "update package exceeds signed length"
        );
        hash.update(&chunk);
        file.write_all(&chunk).await?;
        let elapsed = Duration::from_secs_f64(received as f64 / DOWNLOAD_BYTES_PER_SECOND);
        tokio::time::sleep(elapsed.saturating_sub(started.elapsed())).await;
    }
    check_digest(received, hash, release.length, expected)?;
    file.sync_all().await?;
    drop(file);
    tokio::fs::rename(partial, staging.join(PACKAGE)).await?;
    Ok(())
}

pub fn run_helper() -> bool {
    if env::args_os().nth(1).as_deref() != Some(OsStr::new(APPLY)) {
        return false;
    }
    if let Err(error) = apply_staged() {
        eprintln!("Relay update installation: {error:#}");
    }
    true
}

fn apply_staged() -> Result<()> {
    let helper = env::current_exe()?;
    let staging = helper.parent().context("missing update directory")?;
    ensure!(
        helper.file_name() == Some(OsStr::new(HELPER))
            && staging.file_name() == Some(OsStr::new(STAGING)),
        "invalid update helper location"
    );
    let dir = staging
        .parent()
        .filter(|dir| is_installation(dir))
        .context("missing Relay installation")?;
    let config = Config::build()?.context("updates are disabled for this build")?;
    let lock = open_lock(dir)?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error).context("Relay is still running"),
        }
    }

    install_package(dir, staging, &helper, &config)
}

fn install_package(dir: &Path, staging: &Path, helper: &Path, config: &Config) -> Result<()> {
    let envelope = read_manifest(&staging.join(MANIFEST))?;
    let (version, release) = config.verify(&envelope, unix_now())?;
    ensure!(
        version.cmp_precedence(&config.installed).is_gt(),
        "update is not newer than the installed version"
    );
    let target = dir.join(DESKTOP);
    // A different installation may have taken the lock before the helper started.
    let length = helper.metadata()?.len();
    ensure!(
        length <= MAX_PACKAGE,
        "update helper exceeds the package limit"
    );
    let source = file_digest(helper, length)?;
    check_digest_file(&target, length, source.as_ref())?;
    let package = staging.join(PACKAGE);
    check_digest_file(&package, release.length, &release.checksum()?)?;
    // The desktop releases its lock just before Windows unmaps its executable.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match fs::rename(&package, &target) {
            Ok(()) => break,
            Err(error)
                if (error.kind() == io::ErrorKind::PermissionDenied
                    || error.raw_os_error() == Some(ERROR_SHARING_VIOLATION))
                    && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error).context("could not replace the Relay executable"),
        }
    }
    let _ = fs::remove_file(staging.join(MANIFEST));
    Ok(())
}

fn read_manifest(path: &Path) -> Result<Vec<u8>> {
    let mut envelope = Vec::new();
    File::open(path)?
        .take((MAX_MANIFEST + 1) as u64)
        .read_to_end(&mut envelope)?;
    Ok(envelope)
}

fn check_digest_file(path: &Path, length: u64, expected: &[u8]) -> Result<()> {
    ensure!(
        file_digest(path, length)?.as_ref() == expected,
        "update file checksum does not match"
    );
    Ok(())
}

fn file_digest(path: &Path, length: u64) -> Result<digest::Digest> {
    let mut file = File::open(path)?.take(length + 1);
    let mut buffer = [0; 64 * 1024];
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut received = 0;
    loop {
        let bytes = file.read(&mut buffer)?;
        if bytes == 0 {
            break;
        }
        received += bytes as u64;
        hash.update(&buffer[..bytes]);
    }
    ensure!(received == length, "update file length does not match");
    Ok(hash.finish())
}

fn check_digest(
    received: u64,
    hash: digest::Context,
    length: u64,
    expected: &[u8; 32],
) -> Result<()> {
    ensure!(received == length, "update package length does not match");
    ensure!(
        hash.finish().as_ref() == expected,
        "update package checksum does not match"
    );
    Ok(())
}

fn open_lock(dir: &Path) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(INSTALL_LOCK))
        .context("could not open the Relay installation lock")
}

fn is_installation(dir: &Path) -> bool {
    dir.join(INSTALL_MARKER).is_file() && dir.join(DESKTOP).is_file()
}

fn https_url(value: &str) -> Result<Url> {
    let url = Url::parse(value)?;
    ensure!(
        url.scheme() == "https" && url.username().is_empty() && url.password().is_none(),
        "updates require an HTTPS URL without credentials"
    );
    Ok(url)
}

fn unix_now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

#[cfg(test)]
mod tests;
