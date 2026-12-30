use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use nokhwa::{
    Camera,
    pixel_format::RgbAFormat,
    utils::{ApiBackend, CameraFormat, FrameFormat, RequestedFormat, RequestedFormatType},
};
use windows_capture::{
    capture::{Context, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    monitor::Monitor,
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
    },
    window::Window,
};

use super::*;
use crate::video::cadence::Cadence;

pub(in crate::video) fn run_audio(
    source: Source,
    mode: AudioMode,
    output: mpsc::Sender<SharedAudioFrame>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    use relay_media_server::audio::{FRAME_SAMPLES, RATE, VoiceEncoder};
    use wasapi::{AudioClient, Direction, SampleType, StreamMode, WaveFormat};

    let (pid, include) = match mode {
        AudioMode::Off => return Ok(()),
        AudioMode::System => (std::process::id(), false),
        AudioMode::Application => {
            let Device::Window(handle, pid) = source.device else {
                anyhow::bail!("Select a window to share only its application's audio");
            };
            ensure!(
                pid != std::process::id(),
                "Relay's own playback cannot be shared"
            );
            check_process_window(handle, pid)?;
            (pid, true)
        }
    };
    windows_core::init_mta()?;
    let mut client = AudioClient::new_application_loopback_client(pid, include)
        .join()
        .context("Windows could not start isolated loopback audio")?;
    let format = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, 2, None);
    client.initialize_client(
        &format,
        Direction::Capture,
        StreamMode::EventsShared {
            autoconvert: true,
            buffer_duration_hns: 0,
        },
        None,
    )?;
    let signal = client.set_get_eventhandle()?;
    let input = client.get_audiocaptureclient()?;
    let mut encoder = VoiceEncoder::shared_audio()?;
    let mut raw = vec![0; 8 * FRAME_SAMPLES * 8];
    let mut pcm = [0.0; FRAME_SAMPLES];
    let mut filled = 0;
    let mut sequence = 0;
    let mut next_validation = Instant::now();
    client.start_stream()?;
    let result = (|| -> Result<()> {
        while !stop.load(Relaxed) && !output.is_closed() {
            if include
                && next_validation.elapsed() >= Duration::from_millis(300)
                && let Device::Window(handle, pid) = source.device
            {
                check_process_window(handle, pid)?;
                next_validation = Instant::now();
            }
            let Some(available) = input.get_next_packet_size()?.filter(|size| *size > 0) else {
                let _ = signal.wait_for_event(20);
                continue;
            };
            ensure!(
                (available as usize) * 8 <= raw.len(),
                "The loopback audio buffer exceeded its capture budget"
            );
            let (samples, _) = input.read_from_device(&mut raw)?;
            for sample in raw[..samples as usize * 8].chunks_exact(8) {
                let left = f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]);
                let right = f32::from_le_bytes([sample[4], sample[5], sample[6], sample[7]]);
                let mono = (left + right) * 0.5;
                pcm[filled] = if mono.is_finite() {
                    mono.clamp(-1., 1.)
                } else {
                    0.
                };
                filled += 1;
                if filled == pcm.len() {
                    if let Ok(slot) = output.try_reserve() {
                        slot.send(SharedAudioFrame {
                            data: encoder.encode(&pcm)?,
                            at: Instant::now(),
                            sequence,
                        });
                    }
                    sequence += 1;
                    filled = 0;
                }
            }
        }
        Ok(())
    })();
    let stopping = client.stop_stream();
    result?;
    stopping?;
    Ok(())
}

fn check_process_window(handle: usize, pid: u32) -> Result<()> {
    let window = Window::from_raw_hwnd(handle as *mut std::ffi::c_void);
    ensure!(
        window.is_valid() && window.process_id().ok() == Some(pid),
        "The selected application closed"
    );
    Ok(())
}

pub fn sources() -> Result<Vec<Source>, String> {
    let mut sources = Vec::new();
    let monitors = Monitor::enumerate();
    let windows = Window::enumerate();
    let cameras = nokhwa::query(ApiBackend::MediaFoundation);
    if let Ok(monitors) = &monitors {
        sources.extend(monitors.iter().filter_map(|monitor| {
            Some(Source {
                device: Device::Monitor(monitor.as_raw_hmonitor() as usize),
                name: format!("Display · {}", monitor.name().ok()?),
            })
        }));
    }
    if let Ok(windows) = &windows {
        sources.extend(windows.iter().filter_map(|window| {
            let name = window.title().ok()?;
            (!name.is_empty()).then_some(Source {
                device: Device::Window(window.as_raw_hwnd() as usize, window.process_id().ok()?),
                name,
            })
        }));
    }
    if let Ok(cameras) = cameras {
        sources.extend(cameras.into_iter().map(|camera| Source {
            device: Device::Camera(camera.index().clone(), camera.misc().to_owned()),
            name: format!("Camera · {}", camera.human_name()),
        }));
    }
    if sources.is_empty() {
        return Err(
            "No capture sources are available. Check Windows camera and display permissions."
                .into(),
        );
    }
    Ok(sources)
}

pub(super) fn run(
    source: Source,
    settings: watch::Receiver<Option<Quality>>,
    output: mpsc::Sender<Captured>,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
) -> Result<()> {
    let capture = Handler {
        settings,
        output,
        stop,
        dropped,
        cadence: Cadence::default(),
    };
    match source.device {
        Device::Monitor(handle) => {
            let monitor = Monitor::enumerate()?
                .into_iter()
                .find(|monitor| {
                    monitor.as_raw_hmonitor() as usize == handle
                        && monitor
                            .name()
                            .is_ok_and(|name| source.name == format!("Display · {name}"))
                })
                .context("The selected display is no longer available")?;
            graphics(monitor, capture)
        }
        Device::Window(handle, pid) => {
            let window = Window::enumerate()?
                .into_iter()
                .find(|window| {
                    window.as_raw_hwnd() as usize == handle
                        && window.process_id().ok() == Some(pid)
                        && window.title().ok().as_deref() == Some(&source.name)
                })
                .context(
                    "The selected window is no longer available. Refresh and select it again",
                )?;
            graphics(window, capture)
        }
        Device::Camera(index, device_id) => {
            let device = nokhwa::query(ApiBackend::MediaFoundation)?
                .into_iter()
                .find(|camera| camera.misc() == device_id && camera.index() == &index)
                .context("The selected camera is no longer available")?;
            camera(device.index().clone(), capture)
        }
    }
}

fn graphics<T>(item: T, capture: Handler) -> Result<()>
where
    T: TryInto<windows_capture::settings::GraphicsCaptureItemType> + Send + 'static,
{
    let stop = capture.stop.clone();
    let capture = Handler::start_free_threaded(Settings::new(
        item,
        CursorCaptureSettings::Default,
        DrawBorderSettings::Default,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Rgba8,
        capture,
    ))
    .map_err(|error| anyhow::anyhow!("Windows Graphics Capture could not start: {error}"))?;
    while !stop.load(Relaxed) && !capture.is_finished() {
        std::thread::sleep(Duration::from_millis(20));
    }
    if capture.is_finished() {
        capture
            .wait()
            .map_err(|error| anyhow::anyhow!("Screen capture ended: {error}"))?;
        anyhow::bail!("The display or window closed");
    }
    capture
        .stop()
        .map_err(|error| anyhow::anyhow!("Screen capture could not stop: {error}"))
}

fn camera(index: nokhwa::utils::CameraIndex, mut capture: Handler) -> Result<()> {
    let preferred = CameraFormat::new_from(1280, 720, FrameFormat::MJPEG, 30);
    let mut camera = Camera::with_backend(
        index.clone(),
        RequestedFormat::new::<RgbAFormat>(RequestedFormatType::Closest(preferred)),
        ApiBackend::MediaFoundation,
    )
    .or_else(|_| {
        Camera::with_backend(
            index,
            RequestedFormat::new::<RgbAFormat>(RequestedFormatType::None),
            ApiBackend::MediaFoundation,
        )
    })
    .context(
        "The camera could not open. Check device availability and Windows camera permissions",
    )?;
    let reported = camera.camera_format();
    let formats = camera.compatible_camera_formats().unwrap_or_default();
    // Media Foundation can report just the denominator of the rate after
    // opening. Preserve the selected advertised mode across preview changes.
    let initial = RequestedFormat::new::<RgbAFormat>(RequestedFormatType::Closest(preferred))
        .fulfill(&formats)
        .filter(|mode| {
            mode.resolution() == reported.resolution() && mode.format() == reported.format()
        })
        .unwrap_or(reported);
    let mut active = initial;
    let mut open = false;
    let mut requested = None;
    while !capture.stop.load(Relaxed) {
        let Some(quality) = *capture.settings.borrow() else {
            if open {
                camera.stop_stream()?;
                open = false;
            }
            std::thread::sleep(Duration::from_millis(20));
            continue;
        };
        let mode = (quality.width, quality.height, quality.fps);
        if requested != Some(mode) {
            requested = Some(mode);
            let preferred = camera_mode(&formats, initial, quality);
            if preferred != active {
                if open {
                    camera.stop_stream()?;
                    open = false;
                }
                let exact =
                    |mode| RequestedFormat::new::<RgbAFormat>(RequestedFormatType::Exact(mode));
                active = camera
                    .set_camera_requset(exact(preferred))
                    .or_else(|_| camera.set_camera_requset(exact(initial)))?;
            }
        }
        if !open {
            camera.open_stream()?;
            #[cfg(test)]
            println!(
                "Requested camera mode {active:?}, maximum advertised HD FPS {:?}",
                formats
                    .iter()
                    .filter(|mode| mode.width() >= 1280 && mode.height() >= 720)
                    .map(CameraFormat::frame_rate)
                    .max()
            );
            open = true;
        }
        // Drain the sensor at its own cadence even when only a slower preview
        // is requested. Skip decompression before the next output deadline.
        let raw = camera.frame()?;
        let Some((at, quality)) = capture.due() else {
            continue;
        };
        let Ok(slot) = capture.output.try_reserve() else {
            capture.dropped.fetch_add(1, Relaxed);
            continue;
        };
        let image = if raw.source_frame_format() == FrameFormat::MJPEG {
            let mut reader = image::ImageReader::with_format(
                std::io::Cursor::new(raw.buffer()),
                image::ImageFormat::Jpeg,
            );
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(4096);
            limits.max_image_height = Some(4096);
            limits.max_alloc = Some(80 * 1024 * 1024);
            reader.limits(limits);
            reader.decode()?.into_rgba8()
        } else {
            raw.decode_image::<RgbAFormat>()?
        };
        let (width, height) = (image.width() as usize, image.height() as usize);
        let frame = if quality.fit(width, height) == (width, height) && width >= 2 && height >= 2 {
            RgbaFrame {
                width: image.width(),
                height: image.height(),
                pixels: image.into_raw(),
            }
        } else {
            resize(image.as_raw(), width, height, width * 4, quality)?
        };
        slot.send(Captured { frame, at });
    }
    if open {
        camera.stop_stream()?;
    }
    Ok(())
}

fn camera_mode(formats: &[CameraFormat], initial: CameraFormat, quality: Quality) -> CameraFormat {
    if quality.fps < 30 {
        return initial;
    }
    formats
        .iter()
        .copied()
        .filter(|mode| {
            mode.width() >= 1280
                && mode.height() >= 720
                && mode.width() <= quality.width as u32
                && mode.height() <= quality.height as u32
                && (30..=quality.fps).contains(&mode.frame_rate())
                && matches!(
                    mode.format(),
                    FrameFormat::MJPEG | FrameFormat::YUYV | FrameFormat::NV12
                )
        })
        .max_by_key(|mode| {
            (
                mode.frame_rate(),
                mode.width() * mode.height(),
                mode.format() == FrameFormat::MJPEG,
            )
        })
        .unwrap_or(initial)
}

struct Handler {
    settings: watch::Receiver<Option<Quality>>,
    output: mpsc::Sender<Captured>,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    cadence: Cadence,
}

impl Handler {
    fn due(&mut self) -> Option<(Instant, Quality)> {
        let quality = (*self.settings.borrow())?;
        let now = Instant::now();
        self.cadence
            .due(now, quality.interval())
            .then_some((now, quality))
    }
}

impl GraphicsCaptureApiHandler for Handler {
    type Flags = Self;
    type Error = Box<dyn std::error::Error + Send + Sync>;

    fn new(context: Context<Self>) -> Result<Self, Self::Error> {
        Ok(context.flags)
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        control: InternalCaptureControl,
    ) -> Result<(), Self::Error> {
        if self.stop.load(Relaxed) || self.output.is_closed() {
            control.stop();
            return Ok(());
        }
        let Some((at, quality)) = self.due() else {
            return Ok(());
        };
        let Ok(slot) = self.output.try_reserve() else {
            self.dropped.fetch_add(1, Relaxed);
            return Ok(());
        };
        // Content can change size while WGC is recreating its frame pool.
        let (width, height) = (frame.width() as usize, frame.height() as usize);
        if width < 2 || height < 2 {
            return Ok(());
        }
        let mut mapped = frame.buffer()?;
        let pitch = mapped.row_pitch() as usize;
        let frame = resize(mapped.as_raw_buffer(), width, height, pitch, quality)?;
        slot.send(Captured { frame, at });
        Ok(())
    }
}

fn resize(
    source: &[u8],
    width: usize,
    height: usize,
    pitch: usize,
    quality: Quality,
) -> Result<RgbaFrame> {
    ensure!(
        width > 1
            && height > 1
            && pitch >= width * 4
            && height
                .checked_mul(pitch)
                .is_some_and(|length| length <= source.len()),
        "Invalid capture surface"
    );
    let (out_width, out_height) = quality.fit(width, height);
    ensure!(
        out_width > 1 && out_height > 1,
        "The capture surface is too narrow"
    );
    if (width, height) == (out_width, out_height) && quality.bps != 0 {
        // Both H.264 backends ignore alpha. Copy only visible bytes, without
        // a per-pixel conversion or initializing a second full-size surface.
        let mut pixels = Vec::with_capacity(width * height * 4);
        if pitch == width * 4 {
            pixels.extend_from_slice(&source[..height * pitch]);
        } else {
            for row in source.chunks_exact(pitch).take(height) {
                pixels.extend_from_slice(&row[..width * 4]);
            }
        }
        return Ok(RgbaFrame {
            width: width as u32,
            height: height as u32,
            pixels,
        });
    }
    let offsets: Vec<_> = (0..out_width)
        .map(|x| (x * width / out_width) * 4)
        .collect();
    let mut pixels = vec![255; out_width * out_height * 4];
    for (y, row) in pixels.chunks_exact_mut(out_width * 4).enumerate() {
        let base = (y * height / out_height) * pitch;
        for (&x, pixel) in offsets.iter().zip(row.chunks_exact_mut(4)) {
            let offset = base + x;
            pixel[..3].copy_from_slice(&source[offset..offset + 3]);
        }
    }
    Ok(RgbaFrame {
        width: out_width as u32,
        height: out_height as u32,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_camera_rate_is_selected_only_when_supported() {
        use relay_media_server::video::codec::ProfilePreset;
        let normal = CameraFormat::new_from(1280, 720, FrameFormat::MJPEG, 30);
        let fast = CameraFormat::new_from(1280, 720, FrameFormat::MJPEG, 60);
        let mode = ProfilePreset::Motion.quality();
        assert_eq!(camera_mode(&[normal, fast], normal, mode), fast);
        assert_eq!(camera_mode(&[normal], normal, mode), normal);
        assert_eq!(
            camera_mode(&[normal, fast], normal, ProfilePreset::Games.quality()),
            normal
        );
    }

    #[test]
    fn same_size_capture_skips_padding_and_preserves_visible_rgb() {
        use relay_media_server::video::codec::ProfilePreset;
        let data = [
            1, 2, 3, 4, 5, 6, 7, 8, 99, 99, 99, 99, 9, 10, 11, 12, 13, 14, 15, 16, 99, 99, 99, 99,
        ];
        let quality = ProfilePreset::Motion.quality();
        let output = resize(&data, 2, 2, 12, quality).unwrap();
        assert_eq!(output.pixels, (1..=16u8).collect::<Vec<_>>());
        assert!(resize(&data[..16], 2, 2, 12, quality).is_err());
    }

    async fn captured_tones(source: Source, mode: AudioMode) -> [f64; 2] {
        use relay_media_server::audio::{FRAME_SAMPLES, RATE};

        let (outgoing, mut frames) = mpsc::channel(3);
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let mut capture =
            tokio::task::spawn_blocking(move || run_audio(source, mode, outgoing, stopping));
        let measurement = async {
            let mut decoder = opus::Decoder::new(RATE, opus::Channels::Mono).unwrap();
            let mut energies = [0.0; 2];
            let mut samples = [0.0f32; FRAME_SAMPLES];
            for _ in 0..25 {
                let data = frames.recv().await.expect("loopback PCM frame");
                let count = decoder
                    .decode_float(&data.data, &mut samples, false)
                    .unwrap();
                for (frequency, energy) in [440., 880.].into_iter().zip(&mut energies) {
                    let (real, imaginary) = samples[..count].iter().enumerate().fold(
                        (0., 0.),
                        |(real, imaginary), (index, sample)| {
                            let phase =
                                std::f64::consts::TAU * frequency * index as f64 / f64::from(RATE);
                            (
                                real + f64::from(*sample) * phase.cos(),
                                imaginary + f64::from(*sample) * phase.sin(),
                            )
                        },
                    );
                    *energy += real.hypot(imaginary) / count as f64;
                }
            }
            energies.map(|energy| energy / 25.)
        };
        let tones = tokio::select! {
            result = &mut capture => panic!("WASAPI loopback ended early: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(6), measurement) => result,
        };
        stop.store(true, Relaxed);
        tokio::time::timeout(Duration::from_secs(3), &mut capture)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        tones.unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires two external Windows test processes playing 440 Hz and 880 Hz"]
    async fn application_audio_isolation() {
        let title = std::env::var("RELAY_VIDEO_TEST_WINDOW").expect("440 Hz source window title");
        let source = sources()
            .unwrap()
            .into_iter()
            .find(|source| source.name.contains(&title) && source.supports_application_audio())
            .expect("source window");
        let isolated = captured_tones(source.clone(), AudioMode::Application).await;
        let system = captured_tones(source, AudioMode::System).await;
        assert!(
            isolated[0] > 0.002 && isolated[0] > isolated[1] * 5.,
            "{isolated:?}"
        );
        assert!(system[0] > 0.002 && system[1] > 0.002, "{system:?}");
        eprintln!("WASAPI application/system tone amplitudes: {isolated:?} / {system:?}");
    }
}
