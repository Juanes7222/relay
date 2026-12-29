use std::{
    f32::consts::TAU,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
    thread,
    time::Duration,
};

use anyhow::{Result, bail};
use cpal::{
    Device, DeviceId, FromSample, SampleFormat, SizedSample, Stream, SupportedStreamConfig,
    traits::{DeviceTrait, StreamTrait},
};

use super::{DeviceSelection, choose_config, resolve};

const QUEUE_CAPACITY: usize = 8;

/// Local feedback for a user changing their call controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallCue {
    Mute,
    Unmute,
    Deafen,
    Undeafen,
    Join,
    Leave,
}

impl CallCue {
    const ALL: [Self; 6] = [
        Self::Mute,
        Self::Unmute,
        Self::Deafen,
        Self::Undeafen,
        Self::Join,
        Self::Leave,
    ];

    fn render(self, rate: u32) -> Vec<f32> {
        let mut samples = Vec::new();
        match self {
            Self::Mute => sweep(&mut samples, rate, 94, 690.0, 390.0),
            Self::Unmute => sweep(&mut samples, rate, 94, 390.0, 690.0),
            Self::Deafen | Self::Undeafen => {
                let (first, second) = if self == Self::Deafen {
                    ((565.0, 470.0), (385.0, 290.0))
                } else {
                    ((315.0, 405.0), (495.0, 610.0))
                };
                sweep(&mut samples, rate, 52, first.0, first.1);
                silence(&mut samples, rate, 15);
                sweep(&mut samples, rate, 70, second.0, second.1);
            }
            Self::Join => {
                sweep(&mut samples, rate, 65, 495.0, 585.0);
                silence(&mut samples, rate, 22);
                sweep(&mut samples, rate, 108, 745.0, 890.0);
            }
            Self::Leave => {
                sweep(&mut samples, rate, 60, 790.0, 620.0);
                silence(&mut samples, rate, 25);
                sweep(&mut samples, rate, 116, 460.0, 285.0);
            }
        }
        samples
    }
}

fn silence(samples: &mut Vec<f32>, rate: u32, millis: u32) {
    samples.resize(samples.len() + (rate * millis / 1000) as usize, 0.0);
}

fn sweep(samples: &mut Vec<f32>, rate: u32, millis: u32, start: f32, end: f32) {
    let length = (rate * millis / 1000) as usize;
    let duration = length as f32 / rate as f32;
    samples.extend((0..length).map(|index| {
        let progress = index as f32 / (length - 1) as f32;
        let phase = TAU * duration * progress * (start + (end - start) * progress * 0.5);
        let envelope = (progress * 12.0).min(1.0) * (1.0 - progress).powi(2);
        0.14 * envelope * (phase.sin() + 0.10 * (2.0 * phase).sin())
    }));
}

struct CuePlayback {
    samples: [Vec<f32>; CallCue::ALL.len()],
    remaining: Option<(CallCue, usize)>,
}

impl CuePlayback {
    fn new(rate: u32) -> Self {
        Self {
            samples: CallCue::ALL.map(|cue| cue.render(rate)),
            remaining: None,
        }
    }

    fn idle(&self) -> bool {
        self.remaining.is_none()
    }

    fn start(&mut self, cue: CallCue) {
        self.remaining = Some((cue, 0));
    }

    fn sample(&mut self) -> f32 {
        let Some((cue, cursor)) = self.remaining else {
            return 0.0;
        };
        let samples = &self.samples[cue as usize];
        let next = cursor + 1;
        self.remaining = (next < samples.len()).then_some((cue, next));
        samples[cursor]
    }
}

/// Plays local interface sounds independently of the voice session.
#[derive(Default)]
pub struct CallSounds {
    requests: Option<SyncSender<(DeviceSelection, CallCue)>>,
}

impl CallSounds {
    pub fn play(&mut self, output: DeviceSelection, cue: CallCue) {
        if output == DeviceSelection::Disabled {
            return;
        }
        if self.requests.is_none() {
            let (send, receive) = sync_channel(QUEUE_CAPACITY);
            match thread::Builder::new()
                .name("relay-call-sounds".into())
                .spawn(move || play_requests(receive))
            {
                Ok(_) => self.requests = Some(send),
                Err(error) => tracing::warn!(%error, "could not start call sounds"),
            }
        }
        if let Some(send) = &self.requests {
            let _ = send.try_send((output, cue));
        }
    }
}

fn play_requests(requests: Receiver<(DeviceSelection, CallCue)>) {
    let host = cpal::default_host();
    let mut playback: Option<Output> = None;
    loop {
        let (route, cue) = match requests.recv_timeout(Duration::from_secs(3)) {
            Ok(request) => request,
            Err(RecvTimeoutError::Timeout) => {
                playback = None;
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let Some(device) = resolve(&host, &route, false) else {
            continue;
        };
        let Ok(id) = device.id() else { continue };
        if playback
            .as_ref()
            .is_none_or(|output| output.id != id || output.failed.load(Relaxed))
        {
            playback = match Output::open(&device, id) {
                Ok(output) => Some(output),
                Err(error) => {
                    tracing::warn!(%error, "could not open output for call sounds");
                    None
                }
            };
        }
        if let Some(output) = &playback {
            let _ = output.cues.try_send(cue);
        }
    }
}

struct Output {
    _stream: Stream,
    id: DeviceId,
    failed: Arc<AtomicBool>,
    cues: SyncSender<CallCue>,
}

impl Output {
    fn open(device: &Device, id: DeviceId) -> Result<Self> {
        let config = choose_config(device.supported_output_configs()?)?;
        let (cues, receive) = sync_channel(QUEUE_CAPACITY);
        let failed = Arc::new(AtomicBool::new(false));
        let stream = match config.sample_format() {
            SampleFormat::F32 => cue_stream::<f32>(device, config, receive, failed.clone()),
            SampleFormat::I16 => cue_stream::<i16>(device, config, receive, failed.clone()),
            SampleFormat::I32 => cue_stream::<i32>(device, config, receive, failed.clone()),
            SampleFormat::U16 => cue_stream::<u16>(device, config, receive, failed.clone()),
            _ => bail!("unsupported call sound output format"),
        }?;
        stream.play()?;
        Ok(Self {
            _stream: stream,
            id,
            failed,
            cues,
        })
    }
}

fn cue_stream<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: SupportedStreamConfig,
    cues: Receiver<CallCue>,
    failed: Arc<AtomicBool>,
) -> Result<Stream> {
    let channels = usize::from(config.channels());
    let mut playback = CuePlayback::new(config.sample_rate());
    Ok(device.build_output_stream(
        &config.config(),
        move |output: &mut [T], _| {
            if playback.idle()
                && let Ok(cue) = cues.try_recv()
            {
                playback.start(cue);
            }
            for frame in output.chunks_exact_mut(channels) {
                frame.fill(T::from_sample(playback.sample()));
            }
        },
        move |_| failed.store(true, Relaxed),
        None,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cues_are_distinct_brief_and_bounded_at_device_rates() {
        for rate in [8_000, 44_100, 48_000, 192_000] {
            let mut playback = CuePlayback::new(rate);
            let rendered = CallCue::ALL.map(|cue| {
                playback.start(cue);
                let audio: Vec<_> = (0..rate / 4).map(|_| playback.sample()).collect();
                assert!(playback.idle());
                assert_eq!(audio[0], 0.0);
                assert!(audio.iter().any(|sample| sample.abs() > 0.04));
                assert!(audio.iter().all(|sample| sample.abs() < 0.16));
                audio
            });
            for (index, audio) in rendered.iter().enumerate() {
                assert!(rendered[..index].iter().all(|other| other != audio));
            }
        }
    }
}
