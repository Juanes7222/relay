use std::{f32::consts::TAU, thread};

use super::*;

const POLL_INTERVAL: Duration = Duration::from_millis(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestKind {
    Microphone,
    Output,
}

#[derive(Clone, Copy)]
pub enum TestStatus {
    Starting,
    Monitoring { peak: f32, audible: bool },
    Playing,
    Complete,
    Failed(&'static str),
}

impl TestStatus {
    pub fn active(self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Monitoring { .. } | Self::Playing
        )
    }
}

/// Owns a local-only device test. Dropping the handle cancels it.
pub struct AudioTest {
    pub kind: TestKind,
    stop: Arc<AtomicBool>,
    status: watch::Receiver<TestStatus>,
}

impl AudioTest {
    pub fn start(
        kind: TestKind,
        input: DeviceSelection,
        output: DeviceSelection,
    ) -> std::io::Result<Self> {
        let (send, status) = watch::channel(TestStatus::Starting);
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        thread::Builder::new()
            .name("relay-audio-test".into())
            .spawn(move || {
                let result = run_test(kind, &input, &output, &send, &cancel)
                    .unwrap_or_else(TestStatus::Failed);
                send.send_replace(result);
            })?;
        Ok(Self { kind, stop, status })
    }

    pub fn status(&self) -> TestStatus {
        *self.status.borrow()
    }
}

impl Drop for AudioTest {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

fn run_test(
    kind: TestKind,
    input: &DeviceSelection,
    output: &DeviceSelection,
    status: &watch::Sender<TestStatus>,
    stop: &AtomicBool,
) -> Result<TestStatus, &'static str> {
    let host = cpal::default_host();
    let controls = Arc::new(AudioControls::new(AudioSettings::default()));
    controls.set_connected(true);
    if stop.load(Relaxed) {
        return Ok(TestStatus::Complete);
    }
    match kind {
        TestKind::Microphone => {
            let device =
                resolve(&host, input, true).ok_or("The selected microphone is unavailable.")?;
            let capture = open_capture(&device, controls.clone())
                .map_err(|_| "Could not open the microphone. Check device permissions.")?;
            let playback = (*output != DeviceSelection::Disabled && !stop.load(Relaxed))
                .then(|| test_output(&host, output, controls))
                .transpose()?;
            monitor(capture, playback, status, stop)?;
        }
        TestKind::Output => {
            let playback = test_output(&host, output, controls)?;
            status.send_replace(TestStatus::Playing);
            play(playback, test_tone(), stop)?;
        }
    }
    Ok(TestStatus::Complete)
}

fn test_output(
    host: &Host,
    output: &DeviceSelection,
    controls: Arc<AudioControls>,
) -> Result<Playback, &'static str> {
    let device =
        resolve(host, output, false).ok_or("The selected playback device is unavailable.")?;
    open_playback(&device, controls, false)
        .map_err(|_| "Could not open the selected playback device.")
}

fn monitor(
    mut capture: Capture,
    mut playback: Option<Playback>,
    status: &watch::Sender<TestStatus>,
    stop: &AtomicBool,
) -> Result<(), &'static str> {
    let audible = playback.is_some();
    let mut meter = 0.0_f32;
    let mut last_meter = Instant::now();
    status.send_replace(TestStatus::Monitoring { peak: 0., audible });
    while !stop.load(Relaxed) {
        if capture.status.failed.load(Relaxed) {
            return Err("The microphone disconnected during the test.");
        }
        if playback
            .as_ref()
            .is_some_and(|output| output.status.failed.load(Relaxed))
        {
            return Err("The playback device disconnected during the test.");
        }
        if let Some(frame) = capture
            .samples
            .read(&capture.status)
            .map_err(|_| "Could not read the microphone signal.")?
        {
            let peak = frame
                .iter()
                .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
            meter = meter.max(peak);
            if let Some(output) = &mut playback {
                // Keep the queue bounded so the monitor stays close to live speech.
                output
                    .write(&frame)
                    .map_err(|_| "Could not play the microphone signal.")?;
            }
        } else {
            thread::sleep(POLL_INTERVAL);
        }
        if last_meter.elapsed() >= Duration::from_millis(60) {
            status.send_replace(TestStatus::Monitoring {
                peak: meter.clamp(0., 1.),
                audible,
            });
            meter = 0.;
            last_meter = Instant::now();
        }
    }
    Ok(())
}

fn test_tone() -> Vec<[f32; FRAME_SAMPLES]> {
    const TONE_DURATION: Duration = Duration::from_millis(800);
    const FRAMES: usize = (TONE_DURATION.as_millis() / FRAME_DURATION.as_millis()) as usize;
    (0..FRAMES)
        .map(|frame| {
            std::array::from_fn(|sample| {
                let index = frame * FRAME_SAMPLES + sample;
                let time = index as f32 / RATE as f32;
                let envelope = (time / 0.04).min(1.)
                    * ((TONE_DURATION.as_secs_f32() - time) / 0.08).clamp(0., 1.);
                0.14 * envelope * (TAU * 440. * time).sin()
            })
        })
        .collect()
}

fn play(
    mut playback: Playback,
    frames: Vec<[f32; FRAME_SAMPLES]>,
    stop: &AtomicBool,
) -> Result<(), &'static str> {
    let mut frames = frames.into_iter().peekable();
    let silence = [0.; FRAME_SAMPLES];
    let mut tail = Some(silence);
    let deadline = Instant::now() + FRAME_DURATION * frames.len() as u32 + Duration::from_secs(2);
    while !stop.load(Relaxed) {
        if playback.status.failed.load(Relaxed) || Instant::now() >= deadline {
            return Err("Playback stopped. Check the selected output device.");
        }
        if playback.ring.vacant_len() >= playback.output.len() {
            if let Some(frame) = frames.next().or_else(|| tail.take()) {
                playback
                    .write(&frame)
                    .map_err(|_| "Could not play the test audio.")?;
            } else if playback.ring.occupied_len() == 0 {
                // Samples have reached the device callback. Wait for its queued output to play.
                let drain = Instant::now()
                    + Duration::from_millis(playback.status.delay_ms.load(Relaxed) + 20);
                while Instant::now() < drain && !stop.load(Relaxed) {
                    if playback.status.failed.load(Relaxed) {
                        return Err("The playback device disconnected during the test.");
                    }
                    thread::sleep(POLL_INTERVAL);
                }
                return Ok(());
            }
        }
        thread::sleep(POLL_INTERVAL);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_test_tone_is_bounded_and_fades_to_silence() {
        let frames = test_tone();
        assert_eq!(
            frames.len() as u32 * FRAME_DURATION,
            Duration::from_millis(800)
        );
        assert_eq!(frames[0][0], 0.);
        assert!(frames.last().unwrap()[FRAME_SAMPLES - 1].abs() < 0.001);
        let peak = frames
            .iter()
            .flatten()
            .fold(0.0_f32, |peak, x| peak.max(x.abs()));
        assert!((0.13..=0.15).contains(&peak));
    }
}
