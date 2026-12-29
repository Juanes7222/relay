use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};

use cpal::{
    DeviceId,
    traits::{DeviceTrait, HostTrait},
};
use tokio::sync::watch;

use crate::ProcessingOptions;

const MUTED: u64 = 1;
const DEAFENED: u64 = 2;
const PUSH_TO_TALK: u64 = 4;
const KEY_DOWN: u64 = 8;
const CONNECTED: u64 = 16;
const REVISION_STEP: u64 = 1 << 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceSelection {
    Disabled,
    Default,
    PinnedDefault,
    Fixed(DeviceId),
}

#[derive(Clone)]
pub struct AudioSettings {
    /// Default input resolves once. Reconnects restore only that same hardware ID.
    pub input: DeviceSelection,
    /// Only explicit Default selection follows newly selected system outputs.
    pub output: DeviceSelection,
    pub processing: ProcessingOptions,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            input: DeviceSelection::Disabled,
            output: DeviceSelection::PinnedDefault,
            processing: ProcessingOptions::default(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct AudioState {
    pub input: Option<DeviceId>,
    pub output: Option<DeviceId>,
    pub input_rate: Option<u32>,
    pub output_rate: Option<u32>,
    pub waiting_for_input: bool,
    pub waiting_for_output: bool,
    pub input_peak: f32,
    pub talking: bool,
    pub underruns: u64,
    pub overruns: u64,
    pub playout: crate::audio::AudioStats,
    pub participants: Vec<String>,
    pub audible: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct AudioDevice {
    pub id: DeviceId,
    pub name: String,
    pub input: bool,
    pub output: bool,
}

pub fn list_devices() -> anyhow::Result<Vec<AudioDevice>> {
    let host = cpal::default_host();
    Ok(host
        .devices()?
        .filter_map(|device| {
            let id = device.id().ok()?;
            let name = device.description().ok()?.name().to_owned();
            let input = device
                .supported_input_configs()
                .ok()
                .and_then(|mut configs| configs.next())
                .is_some();
            let output = device
                .supported_output_configs()
                .ok()
                .and_then(|mut configs| configs.next())
                .is_some();
            (input || output).then_some(AudioDevice {
                id,
                name,
                input,
                output,
            })
        })
        .collect())
}

/// Device and audio controls owned by the caller across transport reconnects.
pub struct AudioControls {
    gate: AtomicU64,
    settings: watch::Sender<AudioSettings>,
    gains: watch::Sender<HashMap<String, f32>>,
    pub(super) state: watch::Sender<AudioState>,
}

impl AudioControls {
    pub fn new(settings: AudioSettings) -> Self {
        Self {
            gate: AtomicU64::new(0),
            settings: watch::channel(settings).0,
            gains: watch::channel(HashMap::new()).0,
            state: watch::channel(AudioState::default()).0,
        }
    }

    pub fn settings(&self) -> watch::Receiver<AudioSettings> {
        self.settings.subscribe()
    }
    pub fn state(&self) -> watch::Receiver<AudioState> {
        self.state.subscribe()
    }
    pub(super) fn gains(&self) -> watch::Receiver<HashMap<String, f32>> {
        self.gains.subscribe()
    }

    pub(super) fn pin_default(&self, id: DeviceId, input: bool) {
        self.settings.send_if_modified(|settings| {
            let route = if input {
                &mut settings.input
            } else {
                &mut settings.output
            };
            if *route != DeviceSelection::PinnedDefault
                && !(input && *route == DeviceSelection::Default)
            {
                return false;
            }
            *route = DeviceSelection::Fixed(id);
            true
        });
    }

    pub fn set_input(&self, input: DeviceSelection) {
        if self.settings.send_if_modified(|settings| {
            if settings.input == input {
                return false;
            }
            settings.input = input;
            true
        }) {
            self.gate.fetch_add(REVISION_STEP, Ordering::AcqRel);
        }
    }

    pub fn set_output(&self, output: DeviceSelection) {
        self.settings.send_if_modified(|settings| {
            if settings.output == output {
                return false;
            }
            settings.output = output;
            true
        });
    }

    pub fn set_processing(&self, processing: ProcessingOptions) {
        self.settings.send_if_modified(|settings| {
            if settings.processing == processing {
                return false;
            }
            settings.processing = processing;
            true
        });
    }

    pub fn set_gain(&self, identity: &str, gain: f32) {
        if gain.is_finite() && identity.len() <= 64 {
            self.gains.send_if_modified(|items| {
                if items.len() >= 128 && !items.contains_key(identity) {
                    return false;
                }
                items.insert(identity.to_owned(), gain.clamp(0.0, 2.0));
                true
            });
        }
    }

    /// Exclude device selection, push-to-talk and local playback gains from presence.
    pub fn voice_state(&self) -> relay_protocol::v1::VoiceAudioState {
        let gate = self.gate.load(Ordering::Acquire);
        relay_protocol::v1::VoiceAudioState {
            muted: gate & MUTED != 0,
            deafened: gate & DEAFENED != 0,
        }
    }

    pub fn set_muted(&self, value: bool) {
        self.flag(MUTED, value);
    }
    pub fn set_deafened(&self, value: bool) {
        self.flag(DEAFENED, value);
    }
    pub fn set_push_to_talk(&self, value: bool) {
        self.change_gate(|bits| {
            if value {
                (bits | PUSH_TO_TALK) & !KEY_DOWN
            } else {
                bits & !(PUSH_TO_TALK | KEY_DOWN)
            }
        });
    }
    pub fn set_talk_key(&self, down: bool) {
        self.change_gate(|bits| {
            if down && bits & (CONNECTED | PUSH_TO_TALK) == (CONNECTED | PUSH_TO_TALK) {
                bits | KEY_DOWN
            } else {
                bits & !KEY_DOWN
            }
        });
    }
    pub fn set_connected(&self, connected: bool) {
        if connected {
            self.flag(CONNECTED, true);
        } else {
            self.change_gate(|bits| bits & !(CONNECTED | KEY_DOWN));
        }
    }

    pub fn can_transmit(&self) -> bool {
        self.transmit_revision().is_some()
    }

    /// Identifies the current permission to publish. A mute or route change invalidates queued audio.
    pub fn transmit_revision(&self) -> Option<u64> {
        let gate = self.gate.load(Ordering::Acquire);
        (gate & CONNECTED != 0
            && gate & (MUTED | DEAFENED) == 0
            && (gate & PUSH_TO_TALK == 0 || gate & KEY_DOWN != 0))
            .then_some(gate)
    }

    pub(super) fn can_play(&self) -> bool {
        let gate = self.gate.load(Ordering::Acquire);
        gate & (CONNECTED | DEAFENED) == CONNECTED
    }

    fn flag(&self, flag: u64, value: bool) {
        self.change_gate(|bits| if value { bits | flag } else { bits & !flag });
    }

    fn change_gate(&self, change: impl Fn(u64) -> u64) {
        let _ = self
            .gate
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |previous| {
                let updated = change(previous);
                (previous != updated).then_some(updated.wrapping_add(REVISION_STEP))
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mute_deafen_and_disconnect_override_push_to_talk() {
        let audio = AudioControls::new(AudioSettings::default());
        audio.set_push_to_talk(true);
        audio.set_talk_key(true);
        audio.set_connected(true);
        assert!(!audio.can_transmit());
        audio.set_talk_key(true);
        assert!(audio.can_transmit());
        audio.set_muted(true);
        assert!(!audio.can_transmit());
        assert!(audio.can_play());
        audio.set_deafened(true);
        audio.set_muted(false);
        assert!(!audio.can_transmit());
        assert!(!audio.can_play());
        audio.set_connected(false);
        audio.set_deafened(false);
        audio.set_connected(true);
        assert!(!audio.can_transmit());
    }
}
