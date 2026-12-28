use anyhow::Result;
use nnnoiseless::DenoiseState;
use sonora::{
    AudioProcessing, Config, StreamConfig,
    config::{AdaptiveDigital, EchoCanceller, GainController2},
};

use crate::audio::{FRAME_SAMPLES, RATE};

const BLOCK: usize = 480;

/// Capture processing options. Enable echo cancellation for speaker use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessingOptions {
    pub echo_cancellation: bool,
    pub noise_suppression: bool,
    pub automatic_gain: bool,
    pub voice_activity: bool,
    pub opus_dtx: bool,
}

impl Default for ProcessingOptions {
    fn default() -> Self {
        Self {
            echo_cancellation: false,
            noise_suppression: true,
            automatic_gain: true,
            voice_activity: true,
            opus_dtx: false,
        }
    }
}

impl ProcessingOptions {
    pub const BYPASS: Self = Self {
        echo_cancellation: false,
        noise_suppression: false,
        automatic_gain: false,
        voice_activity: false,
        opus_dtx: false,
    };
}

pub(crate) struct Processing {
    echo: Option<AudioProcessing>,
    denoise: Option<Box<DenoiseState<'static>>>,
    gain: Option<AudioProcessing>,
    options: ProcessingOptions,
    activity_remaining: u8,
}

impl Processing {
    pub(crate) fn new(options: ProcessingOptions) -> Self {
        let engine = |config| {
            AudioProcessing::builder()
                .config(config)
                .capture_config(StreamConfig::new(RATE, 1))
                .render_config(StreamConfig::new(RATE, 1))
                .build()
        };
        Self {
            echo: options.echo_cancellation.then(|| {
                engine(Config {
                    echo_canceller: Some(EchoCanceller::default()),
                    ..Config::default()
                })
            }),
            denoise: (options.noise_suppression || options.voice_activity).then(DenoiseState::new),
            gain: options.automatic_gain.then(|| {
                engine(Config {
                    gain_controller2: Some(GainController2 {
                        adaptive_digital: Some(AdaptiveDigital {
                            max_gain_db: 18.0,
                            initial_gain_db: 0.0,
                            ..AdaptiveDigital::default()
                        }),
                        ..GainController2::default()
                    }),
                    ..Config::default()
                })
            }),
            options,
            activity_remaining: 0,
        }
    }

    pub(crate) fn render(&mut self, pcm: &[f32; FRAME_SAMPLES]) -> Result<()> {
        if let Some(echo) = &mut self.echo {
            let mut output = [0.0; BLOCK];
            for block in pcm.chunks_exact(BLOCK) {
                echo.process_render_f32(&[block], &mut [&mut output])?;
            }
        }
        Ok(())
    }

    pub(crate) fn capture(
        &mut self,
        pcm: &mut [f32; FRAME_SAMPLES],
        delay_ms: i32,
    ) -> Result<bool> {
        for block in pcm.chunks_exact_mut(BLOCK) {
            let mut scratch = [0.0; BLOCK];
            if let Some(echo) = &mut self.echo {
                echo.set_stream_delay_ms(delay_ms.clamp(0, 500))?;
                echo.process_capture_f32(&[block], &mut [&mut scratch])?;
                block.copy_from_slice(&scratch);
            }
            let probability = if let Some(denoise) = &mut self.denoise {
                let mut scaled = [0.0; BLOCK];
                for (target, &sample) in scaled.iter_mut().zip(block.iter()) {
                    *target = sample.clamp(-1.0, 1.0) * 32768.0;
                }
                let probability = denoise.process_frame(&mut scratch, &scaled);
                if self.options.noise_suppression {
                    for (target, sample) in block.iter_mut().zip(scratch) {
                        *target = (sample / 32768.0).clamp(-1.0, 1.0);
                    }
                }
                probability
            } else {
                0.0
            };
            if let Some(gain) = &mut self.gain {
                gain.process_capture_f32(&[block], &mut [&mut scratch])?;
                block.copy_from_slice(&scratch);
            }
            self.update_activity(probability);
        }
        Ok(self.activity_remaining > 0)
    }

    fn update_activity(&mut self, probability: f32) {
        let threshold = if self.activity_remaining == 0 {
            0.65
        } else {
            0.45
        };
        if self.options.voice_activity && probability >= threshold {
            self.activity_remaining = 20;
        } else {
            self.activity_remaining = self.activity_remaining.saturating_sub(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_has_hysteresis_and_200_ms_hangover() {
        let mut processing = Processing::new(ProcessingOptions::default());
        processing.update_activity(0.5);
        assert_eq!(processing.activity_remaining, 0);
        processing.update_activity(0.7);
        processing.update_activity(0.5);
        for _ in 0..19 {
            processing.update_activity(0.0);
        }
        assert_eq!(processing.activity_remaining, 1);
        processing.update_activity(0.0);
        assert_eq!(processing.activity_remaining, 0);
    }

    #[test]
    fn full_pipeline_processes_render_and_capture_at_device_frame_size() {
        let mut processing = Processing::new(ProcessingOptions {
            echo_cancellation: true,
            ..ProcessingOptions::default()
        });
        for index in 0..30 {
            let render = std::array::from_fn(|sample| {
                ((sample + index * FRAME_SAMPLES) as f32 * 0.1).sin() * 0.1
            });
            let mut capture = render.map(|sample| sample * 0.4);
            processing.render(&render).unwrap();
            processing.capture(&mut capture, 20).unwrap();
            assert!(
                capture
                    .iter()
                    .all(|sample| sample.is_finite() && sample.abs() <= 1.0)
            );
        }
    }
}
