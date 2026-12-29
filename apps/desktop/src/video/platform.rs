use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use relay_media_server::video::{
    SourceKind,
    codec::{Quality, RgbaFrame},
};
use tokio::sync::{mpsc, watch};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub(super) device: Device,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Device {
    #[cfg(windows)]
    Monitor(usize),
    #[cfg(windows)]
    Window(usize, u32),
    #[cfg(windows)]
    Camera(nokhwa::utils::CameraIndex, String),
    #[cfg(not(windows))]
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceGroup {
    Display,
    Window,
    Camera,
}

impl Source {
    pub fn group(&self) -> SourceGroup {
        match self.device {
            #[cfg(windows)]
            Device::Camera(..) => SourceGroup::Camera,
            #[cfg(windows)]
            Device::Window(..) => SourceGroup::Window,
            _ => SourceGroup::Display,
        }
    }

    pub fn kind(&self) -> SourceKind {
        match self.group() {
            SourceGroup::Camera => SourceKind::Camera,
            _ => SourceKind::Screen,
        }
    }

    pub fn supports_application_audio(&self) -> bool {
        #[cfg(windows)]
        return matches!(self.device, Device::Window(..));
        #[cfg(not(windows))]
        false
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

pub(super) struct Captured {
    pub frame: RgbaFrame,
    pub at: Instant,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioMode {
    #[default]
    Off,
    System,
    Application,
}

impl fmt::Display for AudioMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Off => "No shared audio",
            Self::System => "System audio (excluding Relay)",
            Self::Application => "Selected application audio",
        })
    }
}

pub(super) struct SharedAudioFrame {
    pub data: bytes::Bytes,
    pub at: Instant,
    pub sequence: u64,
}

pub(super) struct Capture {
    pub frames: mpsc::Receiver<Captured>,
    pub quality: watch::Sender<Option<Quality>>,
    pub worker: tokio::task::JoinHandle<anyhow::Result<()>>,
    pub dropped: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

pub(super) async fn thumbnail(source: Source) -> Option<iced::widget::image::Handle> {
    // Keep the permit on the native worker, including while a cancelled device shuts down.
    static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let limit = if source.group() == SourceGroup::Camera {
        2400
    } else {
        750
    };
    let frame = tokio::time::timeout(Duration::from_millis(limit), async {
        let permit = SLOT.acquire().await.ok()?;
        let mut capture = Capture::start_worker(
            source,
            Quality {
                width: 288,
                height: 162,
                fps: 1,
                bps: 0,
            },
            Some(permit),
        );
        capture.frames.recv().await
    })
    .await
    .ok()??
    .frame;
    Some(iced::widget::image::Handle::from_rgba(
        frame.width,
        frame.height,
        frame.pixels,
    ))
}

impl Capture {
    pub fn start(source: Source, initial: Quality) -> Self {
        Self::start_worker(source, initial, None)
    }

    fn start_worker(
        source: Source,
        initial: Quality,
        permit: Option<tokio::sync::SemaphorePermit<'static>>,
    ) -> Self {
        let (output, frames) = mpsc::channel(1);
        let (quality, settings) = watch::channel(Some(initial));
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let dropped = Arc::new(AtomicU64::new(0));
        let drops = dropped.clone();
        let worker = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            if stopping.load(Relaxed) {
                return Ok(());
            }
            run(source, settings, output, stopping, drops)
        });
        Self {
            frames,
            quality,
            worker,
            stop,
            dropped,
        }
    }

    pub async fn close(&mut self) {
        self.stop.store(true, Relaxed);
        let _ = tokio::time::timeout(Duration::from_millis(350), &mut self.worker).await;
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::run;
#[cfg(windows)]
pub(super) use windows::run_audio;
#[cfg(windows)]
pub use windows::sources;

#[cfg(not(windows))]
pub fn sources() -> Result<Vec<Source>, String> {
    let _ = Device::Unsupported;
    Err("Local video capture is supported on Windows.".into())
}

#[cfg(not(windows))]
fn run(
    _source: Source,
    _settings: watch::Receiver<Option<Quality>>,
    _output: mpsc::Sender<Captured>,
    _stop: Arc<AtomicBool>,
    _dropped: Arc<AtomicU64>,
) -> anyhow::Result<()> {
    anyhow::bail!("Local video capture is supported on Windows")
}

#[cfg(not(windows))]
pub(super) fn run_audio(
    _source: Source,
    _mode: AudioMode,
    _output: mpsc::Sender<SharedAudioFrame>,
    _stop: Arc<AtomicBool>,
) -> anyhow::Result<()> {
    anyhow::bail!("Shared audio capture is supported on Windows")
}

#[cfg(all(windows, test))]
mod tests {
    use super::*;
    use std::time::Duration;

    async fn first_frame(source: Source) {
        let quality = Quality {
            width: 480,
            height: 270,
            fps: 10,
            bps: 0,
        };
        let method = match source.device {
            Device::Monitor(_) => "WGC monitor",
            Device::Window(..) => "WGC window",
            Device::Camera(..) => "Media Foundation camera",
        };
        let started = Instant::now();
        let mut capture = Capture::start(source, quality);
        let frame = tokio::select! {
            result = &mut capture.worker => panic!("{method} returned before capture: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(6), capture.frames.recv()) => result.unwrap().unwrap(),
        };
        assert!(frame.frame.width > 1 && frame.frame.height > 1);
        assert!(frame.frame.width <= 480 && frame.frame.height <= 270);
        assert_eq!(
            frame.frame.pixels.len(),
            (frame.frame.width * frame.frame.height * 4) as usize
        );
        eprintln!(
            "{method}: {}×{}, first frame in {:?}",
            frame.frame.width,
            frame.frame.height,
            started.elapsed()
        );
        capture.stop.store(true, Relaxed);
        tokio::time::timeout(Duration::from_secs(4), &mut capture.worker)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires a test window with the exact title in RELAY_VIDEO_TEST_WINDOW"]
    async fn window_thumbnail_is_bounded() {
        let title = std::env::var("RELAY_VIDEO_TEST_WINDOW").expect("test window title");
        let source = sources()
            .unwrap()
            .into_iter()
            .find(|s| s.name == title && s.group() == SourceGroup::Window)
            .expect("test window");
        let Some(iced::widget::image::Handle::Rgba { width, height, .. }) = thumbnail(source).await
        else {
            panic!("missing window thumbnail");
        };
        assert!((2..=288).contains(&width));
        assert!((2..=162).contains(&height));
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires an interactive Windows desktop and permission to open its capture sources"]
    async fn native_capture_and_shutdown() {
        let devices = sources().unwrap();
        let monitor = devices
            .iter()
            .find(|s| matches!(s.device, Device::Monitor(_)))
            .expect("available monitor");
        first_frame(monitor.clone()).await;
        if let Ok(title) = std::env::var("RELAY_VIDEO_TEST_WINDOW") {
            let window = devices
                .iter()
                .find(|s| matches!(s.device, Device::Window(..)) && s.name.contains(&title))
                .expect("selected test window");
            first_frame(window.clone()).await;
        }
        if let Some(camera) = devices
            .iter()
            .find(|s| matches!(s.device, Device::Camera(..)))
        {
            first_frame(camera.clone()).await;
        }
    }
}
