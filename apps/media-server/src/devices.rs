mod controls;
mod cues;
mod test_audio;
pub use controls::{
    AudioControls, AudioDevice, AudioSettings, AudioState, DeviceSelection, list_devices,
};
pub use cues::{CallCue, CallSounds};
pub use test_audio::{AudioTest, TestKind, TestStatus};

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use bytes::Bytes;
use cpal::{
    Device, DeviceId, FromSample, Host, SampleFormat, SizedSample, Stream, SupportedStreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use ringbuf::{
    HeapCons, HeapProd, HeapRb,
    traits::{Consumer, Observer, Producer, Split},
};
use rubato::{
    Resampler, SincFixedIn, SincFixedOut, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};
use tokio::sync::{mpsc, watch};

use crate::{
    audio::{FRAME_SAMPLES, Mixer, RATE, VoiceEncoder},
    client::{FRAME_DURATION, NetworkStats, VoicePacket},
    processing::Processing,
};

#[derive(Default)]
struct DeviceStatus {
    failed: AtomicBool,
    underruns: AtomicU64,
    overruns: AtomicU64,
    delay_ms: AtomicU64,
}

pub struct CapturedVoice {
    pub frame_number: u64,
    pub opus: Bytes,
    pub permission: u64,
}

struct ClearAudioState(Arc<AudioControls>);

impl Drop for ClearAudioState {
    fn drop(&mut self) {
        self.0.state.send_replace(AudioState::default());
    }
}

struct Capture {
    _stream: Stream,
    samples: SampleReader,
    status: Arc<DeviceStatus>,
    sample_rate: u32,
}

struct SampleReader {
    ring: HeapCons<f32>,
    resampler: SincFixedOut<f32>,
    input: Vec<f32>,
}

struct Playback {
    _stream: Stream,
    ring: HeapProd<f32>,
    resampler: SincFixedIn<f32>,
    output: Vec<f32>,
    target: usize,
    average: f64,
    reference: Option<SampleReader>,
    status: Arc<DeviceStatus>,
    sample_rate: u32,
}

pub fn run(
    controls: Arc<AudioControls>,
    mut incoming: mpsc::Receiver<VoicePacket>,
    outgoing: mpsc::Sender<CapturedVoice>,
    mut network: watch::Receiver<NetworkStats>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    let _clear_state = ClearAudioState(controls.clone());
    let host = cpal::default_host();
    let mut settings = controls.settings();
    let mut options = settings.borrow_and_update().clone();
    let mut gains = controls.gains();
    let mut playback: Option<(DeviceId, Playback)> = None;
    let mut capture: Option<(DeviceId, Capture)> = None;
    let mut encoder = VoiceEncoder::new()?;
    encoder.set_dtx(options.processing.opus_dtx)?;
    let mut processing = Processing::new(options.processing);
    let mut mixer = Mixer::default();
    let mut next = Instant::now();
    let mut next_report = next + Duration::from_secs(5);
    let mut next_meter = next;
    let mut next_device_poll = next;
    let mut frame_number = 0_u64;
    let mut previous_permission = None;
    let mut recovering = None;

    while !stop.load(Relaxed) {
        let now = Instant::now();
        let changed = settings.has_changed().unwrap_or(false);
        let mut reset = false;
        if changed {
            let updated = settings.borrow_and_update().clone();
            if options.input != updated.input {
                capture = None;
                reset = true;
            }
            if options.output != updated.output
                || options.processing.echo_cancellation != updated.processing.echo_cancellation
            {
                playback = None;
                reset = true;
            }
            if updated.processing != options.processing {
                encoder.set_dtx(updated.processing.opus_dtx)?;
                reset = true;
            }
            options = updated;
        }
        if capture
            .as_ref()
            .is_some_and(|(_, device)| device.status.failed.load(Relaxed))
        {
            capture = None;
            reset = true;
        }
        if playback
            .as_ref()
            .is_some_and(|(_, device)| device.status.failed.load(Relaxed))
        {
            playback = None;
            reset = true;
        }
        if now >= next_device_poll || changed {
            next_device_poll = now + Duration::from_secs(1);
            if capture.is_none()
                && let Some(device) = resolve(&host, &options.input, true)
                && let Ok(id) = device.id()
            {
                if matches!(
                    options.input,
                    DeviceSelection::Default | DeviceSelection::PinnedDefault
                ) {
                    options.input = DeviceSelection::Fixed(id.clone());
                    controls.pin_default(id.clone(), true);
                }
                if let Ok(stream) = open_capture(&device, controls.clone()) {
                    capture = Some((id, stream));
                    reset = true;
                }
            }
            let output = resolve(&host, &options.output, false)
                .and_then(|device| Some((device.id().ok()?, device)));
            if options.output == DeviceSelection::PinnedDefault
                && let Some((id, _)) = &output
            {
                options.output = DeviceSelection::Fixed(id.clone());
                controls.pin_default(id.clone(), false);
            }
            if playback.as_ref().map(|(id, _)| id) != output.as_ref().map(|(id, _)| id) {
                playback = output.and_then(|(id, device)| {
                    open_playback(
                        &device,
                        controls.clone(),
                        options.processing.echo_cancellation,
                    )
                    .ok()
                    .map(|stream| (id, stream))
                });
                reset = true;
            }
            let missing = (
                options.input != DeviceSelection::Disabled && capture.is_none(),
                options.output != DeviceSelection::Disabled && playback.is_none(),
            );
            if recovering != Some(missing) {
                if missing.0 || missing.1 {
                    tracing::warn!(
                        input = missing.0,
                        output = missing.1,
                        "waiting for selected voice devices"
                    );
                }
                recovering = Some(missing);
            }
        }
        if gains.has_changed().unwrap_or(true) || frame_number == 0 {
            for (user, gain) in gains.borrow_and_update().iter() {
                mixer.set_gain(user, *gain);
            }
        }
        for _ in 0..128 {
            match incoming.try_recv() {
                Ok(packet) => mixer.push(packet)?,
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => return Ok(()),
            }
        }
        let pcm = mixer.mix(now);
        let permission = controls.transmit_revision();
        if reset || permission != previous_permission {
            processing = Processing::new(options.processing);
            encoder = VoiceEncoder::new()?;
            encoder.set_dtx(options.processing.opus_dtx)?;
            encoder.update_network(*network.borrow_and_update())?;
            if let Some((_, capture)) = &mut capture {
                capture.samples.discard();
            }
        }
        previous_permission = permission;
        let render_delay = if let Some((_, playback)) = &mut playback {
            if let Some(reference) = &mut playback.reference {
                let reference = reference
                    .read(&playback.status)?
                    .unwrap_or([0.0; FRAME_SAMPLES]);
                processing.render(&reference)?;
            }
            playback.write(if controls.can_play() {
                &pcm
            } else {
                &[0.0; FRAME_SAMPLES]
            })?;
            playback.status.delay_ms.load(Relaxed)
        } else {
            processing.render(&[0.0; FRAME_SAMPLES])?;
            0
        };
        frame_number += 1;

        let mut peak = 0.0f32;
        let mut talking = false;
        if let Some((_, capture)) = &mut capture {
            if network.has_changed().unwrap_or(false) {
                encoder.update_network(*network.borrow_and_update())?;
            }
            if let Some(permission) = permission
                && let Some(mut frame) = capture.samples.read(&capture.status)?
                && !settings.has_changed().unwrap_or(true)
            {
                let delay = (capture.status.delay_ms.load(Relaxed) + render_delay).min(500) as i32;
                talking = processing.capture(&mut frame, delay)?;
                peak = frame
                    .iter()
                    .fold(0.0f32, |maximum, sample| maximum.max(sample.abs()));
                let opus = encoder.encode(&frame)?;
                let packet = CapturedVoice {
                    frame_number,
                    opus,
                    permission,
                };
                if matches!(
                    outgoing.try_send(packet),
                    Err(mpsc::error::TrySendError::Closed(_))
                ) {
                    return Ok(());
                }
            }
        }

        let underruns = playback
            .as_ref()
            .map_or(0, |(_, device)| device.status.underruns.load(Relaxed));
        let overruns = playback
            .as_ref()
            .map_or(0, |(_, device)| device.status.overruns.load(Relaxed))
            + capture
                .as_ref()
                .map_or(0, |(_, device)| device.status.overruns.load(Relaxed));
        if now >= next_meter {
            controls.state.send_replace(AudioState {
                input: capture.as_ref().map(|(id, _)| id.clone()),
                output: playback.as_ref().map(|(id, _)| id.clone()),
                input_rate: capture.as_ref().map(|(_, capture)| capture.sample_rate),
                output_rate: playback.as_ref().map(|(_, playback)| playback.sample_rate),
                waiting_for_input: options.input != DeviceSelection::Disabled && capture.is_none(),
                waiting_for_output: options.output != DeviceSelection::Disabled
                    && playback.is_none(),
                input_peak: peak,
                talking,
                underruns,
                overruns,
                playout: mixer.stats(),
                participants: mixer.active_sources().map(str::to_owned).collect(),
                audible: mixer.audible_sources(now).map(str::to_owned).collect(),
            });
            next_meter = now + Duration::from_millis(100);
        }
        if now >= next_report {
            tracing::info!(
                audio = ?mixer.stats(),
                underruns,
                overruns,
                "voice playout statistics"
            );
            next_report = now + std::time::Duration::from_secs(5);
        }
        next += FRAME_DURATION;
        if next < now {
            next = now + FRAME_DURATION;
        }
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    Ok(())
}

fn resolve(host: &Host, selection: &DeviceSelection, input: bool) -> Option<Device> {
    match selection {
        DeviceSelection::Fixed(id) => host.device_by_id(id),
        DeviceSelection::Default | DeviceSelection::PinnedDefault if input => {
            host.default_input_device()
        }
        DeviceSelection::Default | DeviceSelection::PinnedDefault => host.default_output_device(),
        DeviceSelection::Disabled => None,
    }
}

impl SampleReader {
    fn new(sample_rate: u32) -> Result<(Self, HeapProd<f32>)> {
        let ratio = f64::from(RATE) / f64::from(sample_rate);
        let resampler = SincFixedOut::new(ratio, 1.01, sinc_parameters(), FRAME_SAMPLES, 1)?;
        let input = vec![0.0; resampler.input_frames_max()];
        let (producer, ring) = HeapRb::new(input.len() * 4).split();
        Ok((
            Self {
                ring,
                resampler,
                input,
            },
            producer,
        ))
    }

    fn discard(&mut self) {
        self.ring.clear();
        self.resampler.reset();
    }

    fn read(&mut self, status: &DeviceStatus) -> Result<Option<[f32; FRAME_SAMPLES]>> {
        let needed = self.resampler.input_frames_next();
        let queued = self.ring.occupied_len();
        if queued < needed {
            return Ok(None);
        }
        if queued >= needed * 3 {
            self.ring.skip(needed);
            status.overruns.fetch_add(1, Relaxed);
        }
        self.ring.pop_slice(&mut self.input[..needed]);
        let mut frame = [0.0; FRAME_SAMPLES];
        self.resampler
            .process_into_buffer(&[&self.input[..needed]], &mut [&mut frame], None)?;
        Ok(Some(frame))
    }
}

impl Playback {
    fn write(&mut self, pcm: &[f32; FRAME_SAMPLES]) -> Result<()> {
        let queued = self.ring.occupied_len() as f64 / self.target as f64;
        self.average += (queued - self.average) / 32.0;
        let correction = ((1.0 - self.average) * 0.002).clamp(-0.002, 0.002);
        self.resampler
            .set_resample_ratio_relative(1.0 + correction, true)?;
        let (_, written) =
            self.resampler
                .process_into_buffer(&[pcm], &mut [&mut self.output], None)?;
        if self.ring.vacant_len() >= written {
            self.ring.push_slice(&self.output[..written]);
        } else {
            self.status.overruns.fetch_add(1, Relaxed);
        }
        Ok(())
    }
}

fn sinc_parameters() -> SincInterpolationParameters {
    SincInterpolationParameters {
        sinc_len: 128,
        f_cutoff: 0.9,
        oversampling_factor: 64,
        interpolation: SincInterpolationType::Linear,
        window: WindowFunction::BlackmanHarris2,
    }
}

fn open_capture(device: &Device, controls: Arc<AudioControls>) -> Result<Capture> {
    let config = choose_config(device.supported_input_configs()?)?;
    let sample_rate = config.sample_rate();
    let (samples, producer) = SampleReader::new(sample_rate)?;
    let status = Arc::new(DeviceStatus::default());
    let stream = match config.sample_format() {
        SampleFormat::F32 => {
            capture_stream::<f32>(device, config, producer, status.clone(), controls)?
        }
        SampleFormat::I16 => {
            capture_stream::<i16>(device, config, producer, status.clone(), controls)?
        }
        SampleFormat::I32 => {
            capture_stream::<i32>(device, config, producer, status.clone(), controls)?
        }
        SampleFormat::U16 => {
            capture_stream::<u16>(device, config, producer, status.clone(), controls)?
        }
        _ => bail!("unsupported microphone sample format"),
    };
    stream
        .play()
        .context("could not start microphone capture")?;
    Ok(Capture {
        _stream: stream,
        samples,
        status,
        sample_rate,
    })
}

fn open_playback(
    device: &Device,
    controls: Arc<AudioControls>,
    echo_cancellation: bool,
) -> Result<Playback> {
    let config = choose_config(device.supported_output_configs()?)?;
    let sample_rate = config.sample_rate();
    let ratio = f64::from(sample_rate) / f64::from(RATE);
    let target = (sample_rate / 50) as usize;
    let resampler = SincFixedIn::new(ratio, 1.01, sinc_parameters(), FRAME_SAMPLES, 1)?;
    let output = vec![0.0; resampler.output_frames_max()];
    let (mut ring, consumer) = HeapRb::new(output.len() * 3).split();
    ring.push_slice(&output[..target]);
    let (reference, samples) = if echo_cancellation {
        let (reader, writer) = SampleReader::new(config.sample_rate())?;
        (Some(reader), Some(writer))
    } else {
        (None, None)
    };
    let status = Arc::new(DeviceStatus::default());
    let route = OutputRoute {
        reference: samples,
        status: status.clone(),
        controls,
    };
    let stream = match config.sample_format() {
        SampleFormat::F32 => playback_stream::<f32>(device, config, consumer, route)?,
        SampleFormat::I16 => playback_stream::<i16>(device, config, consumer, route)?,
        SampleFormat::I32 => playback_stream::<i32>(device, config, consumer, route)?,
        SampleFormat::U16 => playback_stream::<u16>(device, config, consumer, route)?,
        _ => bail!("unsupported audio output sample format"),
    };
    stream.play().context("could not start audio playback")?;
    Ok(Playback {
        _stream: stream,
        ring,
        resampler,
        output,
        target,
        average: 1.0,
        reference,
        status,
        sample_rate,
    })
}

fn choose_config(
    configs: impl Iterator<Item = cpal::SupportedStreamConfigRange>,
) -> Result<SupportedStreamConfig> {
    configs
        .filter(|range| {
            range.min_sample_rate() <= 192_000
                && range.max_sample_rate() >= 8_000
                && matches!(
                    range.sample_format(),
                    SampleFormat::F32 | SampleFormat::I16 | SampleFormat::I32 | SampleFormat::U16
                )
        })
        .min_by_key(|range| {
            (
                RATE.abs_diff(RATE.clamp(range.min_sample_rate(), range.max_sample_rate())),
                range.channels(),
                range.sample_format() != SampleFormat::F32,
            )
        })
        .map(|range| {
            range.with_sample_rate(RATE.clamp(range.min_sample_rate(), range.max_sample_rate()))
        })
        .context("device has no supported PCM configuration")
}

fn capture_stream<T: SizedSample>(
    device: &Device,
    config: SupportedStreamConfig,
    mut output: HeapProd<f32>,
    status: Arc<DeviceStatus>,
    controls: Arc<AudioControls>,
) -> Result<Stream>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels());
    let failed = status.clone();
    Ok(device.build_input_stream(
        &config.config(),
        move |input: &[T], info| {
            if !controls.can_transmit() {
                return;
            }
            let timing = info.timestamp();
            let delay = timing
                .callback
                .duration_since(&timing.capture)
                .unwrap_or_default();
            status
                .delay_ms
                .store(delay.as_millis().min(500) as u64, Relaxed);
            for frame in input.chunks_exact(channels) {
                let mono = frame
                    .iter()
                    .map(|&sample| sample.to_sample::<f32>())
                    .sum::<f32>()
                    / channels as f32;
                if output.try_push(mono).is_err() {
                    status.overruns.fetch_add(1, Relaxed);
                    break;
                }
            }
        },
        move |_| {
            failed.failed.store(true, Relaxed);
        },
        None,
    )?)
}

struct OutputRoute {
    reference: Option<HeapProd<f32>>,
    status: Arc<DeviceStatus>,
    controls: Arc<AudioControls>,
}

fn playback_stream<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: SupportedStreamConfig,
    mut input: HeapCons<f32>,
    route: OutputRoute,
) -> Result<Stream> {
    let OutputRoute {
        mut reference,
        status,
        controls,
    } = route;
    let channels = usize::from(config.channels());
    let failed = status.clone();
    Ok(device.build_output_stream(
        &config.config(),
        move |output: &mut [T], info| {
            let audible = controls.can_play();
            let timing = info.timestamp();
            let delay = timing
                .playback
                .duration_since(&timing.callback)
                .unwrap_or_default();
            status
                .delay_ms
                .store(delay.as_millis().min(500) as u64, Relaxed);
            let mut missing = false;
            for frame in output.chunks_exact_mut(channels) {
                let sample = input.try_pop().unwrap_or_else(|| {
                    missing = true;
                    0.0
                });
                let sample = if audible { sample } else { 0.0 };
                frame.fill(T::from_sample(sample));
                if let Some(reference) = &mut reference {
                    let _ = reference.try_push(sample);
                }
            }
            if missing {
                status.underruns.fetch_add(1, Relaxed);
            }
        },
        move |_| {
            failed.failed.store(true, Relaxed);
        },
        None,
    )?)
}
