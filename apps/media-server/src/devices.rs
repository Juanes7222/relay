use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::Instant,
};

use anyhow::{Context, Result, bail};
use bytes::Bytes;
use cpal::{
    Device, FromSample, SampleFormat, SizedSample, Stream, SupportedStreamConfig,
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
};

#[derive(Default)]
struct DeviceStatus {
    failed: AtomicBool,
    underruns: AtomicU64,
    overruns: AtomicU64,
}

pub struct CapturedVoice {
    pub frame_number: u64,
    pub opus: Bytes,
}

struct Capture {
    _stream: Stream,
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
}

pub fn run(
    microphone: bool,
    mut incoming: mpsc::Receiver<VoicePacket>,
    outgoing: mpsc::Sender<CapturedVoice>,
    mut network: watch::Receiver<NetworkStats>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    let status = Arc::new(DeviceStatus::default());
    let host = cpal::default_host();
    let speaker = host
        .default_output_device()
        .context("no default audio output device")?;
    let mut playback = open_playback(&speaker, status.clone())?;
    let mut capture = if microphone {
        let input = host
            .default_input_device()
            .context("no default microphone")?;
        Some(open_capture(&input, status.clone())?)
    } else {
        None
    };
    let mut encoder = microphone.then(VoiceEncoder::new).transpose()?;
    let mut mixer = Mixer::default();
    let mut next = Instant::now();
    let mut next_report = next + std::time::Duration::from_secs(5);
    let mut frame_number = 0_u64;

    while !stop.load(Relaxed) {
        if status.failed.load(Relaxed) {
            bail!("audio device stopped or reported an error");
        }
        for _ in 0..128 {
            match incoming.try_recv() {
                Ok(packet) => mixer.push(packet)?,
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => return Ok(()),
            }
        }
        let now = Instant::now();
        let pcm = mixer.mix(now);
        playback.write(&pcm, &status)?;
        frame_number += 1;

        if let (Some(capture), Some(encoder)) = (&mut capture, &mut encoder) {
            if network.has_changed().unwrap_or(false) {
                encoder.update_network(*network.borrow_and_update())?;
            }
            if let Some(frame) = capture.read(&status)? {
                let opus = encoder.encode(&frame)?;
                let packet = CapturedVoice { frame_number, opus };
                if matches!(
                    outgoing.try_send(packet),
                    Err(mpsc::error::TrySendError::Closed(_))
                ) {
                    return Ok(());
                }
            }
        }

        if now >= next_report {
            tracing::info!(
                audio = ?mixer.stats(),
                underruns = status.underruns.load(Relaxed),
                overruns = status.overruns.load(Relaxed),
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

impl Capture {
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
    fn write(&mut self, pcm: &[f32; FRAME_SAMPLES], status: &DeviceStatus) -> Result<()> {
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
            status.overruns.fetch_add(1, Relaxed);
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

fn open_capture(device: &Device, status: Arc<DeviceStatus>) -> Result<Capture> {
    let config = choose_config(device.supported_input_configs()?)?;
    let ratio = f64::from(RATE) / f64::from(config.sample_rate());
    let resampler = SincFixedOut::new(ratio, 1.01, sinc_parameters(), FRAME_SAMPLES, 1)?;
    let input = vec![0.0; resampler.input_frames_max()];
    let (producer, ring) = HeapRb::new(input.len() * 4).split();
    let stream = match config.sample_format() {
        SampleFormat::F32 => capture_stream::<f32>(device, config, producer, status)?,
        SampleFormat::I16 => capture_stream::<i16>(device, config, producer, status)?,
        SampleFormat::I32 => capture_stream::<i32>(device, config, producer, status)?,
        SampleFormat::U16 => capture_stream::<u16>(device, config, producer, status)?,
        _ => bail!("unsupported microphone sample format"),
    };
    stream
        .play()
        .context("could not start microphone capture")?;
    Ok(Capture {
        _stream: stream,
        ring,
        resampler,
        input,
    })
}

fn open_playback(device: &Device, status: Arc<DeviceStatus>) -> Result<Playback> {
    let config = choose_config(device.supported_output_configs()?)?;
    let ratio = f64::from(config.sample_rate()) / f64::from(RATE);
    let target = (config.sample_rate() / 50) as usize;
    let resampler = SincFixedIn::new(ratio, 1.01, sinc_parameters(), FRAME_SAMPLES, 1)?;
    let output = vec![0.0; resampler.output_frames_max()];
    let (mut ring, consumer) = HeapRb::new(output.len() * 3).split();
    ring.push_slice(&output[..target]);
    let stream = match config.sample_format() {
        SampleFormat::F32 => playback_stream::<f32>(device, config, consumer, status)?,
        SampleFormat::I16 => playback_stream::<i16>(device, config, consumer, status)?,
        SampleFormat::I32 => playback_stream::<i32>(device, config, consumer, status)?,
        SampleFormat::U16 => playback_stream::<u16>(device, config, consumer, status)?,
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
) -> Result<Stream>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels());
    let failed = status.clone();
    Ok(device.build_input_stream(
        &config.config(),
        move |input: &[T], _| {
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

fn playback_stream<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: SupportedStreamConfig,
    mut input: HeapCons<f32>,
    status: Arc<DeviceStatus>,
) -> Result<Stream> {
    let channels = usize::from(config.channels());
    let failed = status.clone();
    Ok(device.build_output_stream(
        &config.config(),
        move |output: &mut [T], _| {
            let mut missing = false;
            for frame in output.chunks_exact_mut(channels) {
                let sample = input.try_pop().unwrap_or_else(|| {
                    missing = true;
                    0.0
                });
                frame.fill(T::from_sample(sample));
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
