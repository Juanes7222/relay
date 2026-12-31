use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use bytes::Bytes;
use opus::{Application, Bitrate, Channels, Decoder, Encoder};

use crate::client::{FRAME_DURATION, VoicePacket};

pub const RATE: u32 = 48_000;
pub const FRAME_SAMPLES: usize = 960;
const START_FRAMES: usize = 2;
const MAX_FRAMES: usize = 6;
const BUFFER_LIMIT: usize = MAX_FRAMES * 2;
const TRACK_IDLE: Duration = Duration::from_secs(1);

pub struct VoiceEncoder {
    encoder: Encoder,
    scratch: [u8; 1275],
}

impl VoiceEncoder {
    pub fn new() -> opus::Result<Self> {
        Self::configured(Application::Voip, 40_000)
    }

    pub fn shared_audio() -> opus::Result<Self> {
        Self::configured(Application::Audio, 64_000)
    }

    fn configured(application: Application, bitrate: i32) -> opus::Result<Self> {
        let mut encoder = Encoder::new(RATE, Channels::Mono, application)?;
        encoder.set_bitrate(Bitrate::Bits(bitrate))?;
        encoder.set_vbr(true)?;
        encoder.set_inband_fec(true)?;
        encoder.set_packet_loss_perc(10)?;
        Ok(Self {
            encoder,
            scratch: [0; 1275],
        })
    }

    pub fn encode(&mut self, pcm: &[f32; FRAME_SAMPLES]) -> opus::Result<Bytes> {
        let size = self.encoder.encode_float(pcm, &mut self.scratch)?;
        Ok(Bytes::copy_from_slice(&self.scratch[..size]))
    }

    pub fn set_dtx(&mut self, enabled: bool) -> opus::Result<()> {
        self.encoder.set_dtx(enabled)
    }

    pub fn update_network(&mut self, stats: crate::client::NetworkStats) -> opus::Result<()> {
        if let Some(bps) = stats.estimated_uplink_bps.filter(|bps| bps.is_finite()) {
            self.encoder
                .set_bitrate(Bitrate::Bits((bps * 0.75).clamp(32_000.0, 64_000.0) as i32))?;
        }
        if let Some(loss) = stats.uplink_loss_fraction.filter(|loss| loss.is_finite()) {
            self.encoder
                .set_packet_loss_perc((loss * 100.0).round().clamp(0.0, 25.0) as i32)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AudioStats {
    pub packets: u64,
    pub late_or_duplicate: u64,
    pub invalid: u64,
    pub trimmed: u64,
    pub rebuffer_frames: u64,
    pub missing_frames: u64,
    pub fec_attempts: u64,
    pub concealed_frames: u64,
    pub max_jitter_ms: f64,
    pub max_target_ms: u32,
    pub current_target_ms: u32,
}

#[derive(Default)]
pub struct Mixer {
    tracks: HashMap<Arc<str>, Playout>,
    gains: HashMap<String, f32>,
    stats: AudioStats,
}

impl Mixer {
    pub fn stats(&self) -> AudioStats {
        self.stats
    }

    pub fn active_sources(&self) -> impl Iterator<Item = &str> {
        self.tracks
            .keys()
            .filter(|id| !is_shared_audio(id))
            .map(|id| participant_identity(id))
    }

    /// Sources with recently decoded non-silent audio, before local gain is applied.
    pub fn audible_sources(&self, now: Instant) -> impl Iterator<Item = &str> {
        self.tracks.iter().filter_map(move |(id, track)| {
            if is_shared_audio(id) {
                return None;
            }
            track
                .audible_at
                .filter(|at| now.saturating_duration_since(*at) <= Duration::from_millis(200))
                .map(|_| participant_identity(id))
        })
    }

    pub fn set_gain(&mut self, participant: &str, gain: f32) {
        if gain.is_finite() && (self.gains.len() < 128 || self.gains.contains_key(participant)) {
            self.gains
                .insert(participant.to_owned(), gain.clamp(0.0, 2.0));
        }
    }

    pub fn push(&mut self, packet: VoicePacket) -> opus::Result<()> {
        if opus::packet::get_nb_samples(&packet.rtp.payload, RATE).ok() != Some(FRAME_SAMPLES) {
            self.stats.invalid += 1;
            return Ok(());
        }
        if let Some(track) = self.tracks.get_mut(&packet.participant) {
            track.push(packet, &mut self.stats);
        } else if self.tracks.len() < 24 {
            let mut track = Playout::new(packet.received_at)?;
            let participant = packet.participant.clone();
            track.push(packet, &mut self.stats);
            self.tracks.insert(participant, track);
        }
        Ok(())
    }

    pub fn mix(&mut self, now: Instant) -> [f32; FRAME_SAMPLES] {
        self.tracks
            .retain(|_, track| now.saturating_duration_since(track.last_arrival) < TRACK_IDLE);
        let mut mix = [0.0; FRAME_SAMPLES];
        let mut active = 0_u16;
        self.stats.current_target_ms = 0;
        for (id, track) in &mut self.tracks {
            self.stats.current_target_ms =
                self.stats.current_target_ms.max(track.target as u32 * 20);
            let mut pcm = [0.0; FRAME_SAMPLES];
            let identity = participant_identity(id);
            let gain = self.gains.get(identity).copied().unwrap_or(1.0);
            if track.render(now, &mut pcm, &mut self.stats) {
                if pcm.iter().map(|sample| sample * sample).sum::<f32>()
                    > FRAME_SAMPLES as f32 * 0.0001
                {
                    track.audible_at = Some(now);
                }
                if gain > 0.0 {
                    active += 1;
                    for (sum, sample) in mix.iter_mut().zip(pcm) {
                        *sum += sample * gain;
                    }
                }
            }
        }
        let scale = f32::from(active.max(1)).sqrt().recip();
        for sample in &mut mix {
            *sample = (*sample * scale).clamp(-1.0, 1.0);
        }
        mix
    }
}

fn participant_identity(stream: &str) -> &str {
    stream.split_once('/').map_or(stream, |(user, _)| user)
}

fn is_shared_audio(stream: &str) -> bool {
    stream.starts_with(crate::video::SHARE_AUDIO_PREFIX)
}

struct Playout {
    decoder: Decoder,
    pending: HashMap<u16, Bytes>,
    next_sequence: Option<u16>,
    started: bool,
    first_arrival: Instant,
    last_arrival: Instant,
    last_timestamp: Option<u32>,
    jitter_ms: f64,
    target: usize,
    active_target: usize,
    ticks_since_trim: usize,
    missing_run: usize,
    audible_at: Option<Instant>,
}

impl Playout {
    fn new(now: Instant) -> opus::Result<Self> {
        Ok(Self {
            decoder: Decoder::new(RATE, Channels::Mono)?,
            pending: HashMap::with_capacity(BUFFER_LIMIT),
            next_sequence: None,
            started: false,
            first_arrival: now,
            last_arrival: now,
            last_timestamp: None,
            jitter_ms: 0.0,
            target: START_FRAMES,
            active_target: START_FRAMES,
            ticks_since_trim: 0,
            missing_run: 0,
            audible_at: None,
        })
    }

    fn reset_playout(&mut self) {
        self.pending.clear();
        self.next_sequence = None;
        self.started = false;
        self.last_timestamp = None;
        self.missing_run = 0;
        self.jitter_ms = 0.0;
        self.target = START_FRAMES;
        self.active_target = START_FRAMES;
        self.ticks_since_trim = 0;
        let _ = self.decoder.reset_state();
    }

    fn push(&mut self, packet: VoicePacket, stats: &mut AudioStats) {
        let sequence = packet.rtp.header.sequence_number;
        if let Some(next) = self.next_sequence {
            let distance = sequence.wrapping_sub(next) as i16;
            if distance >= BUFFER_LIMIT as i16 {
                self.reset_playout();
            } else if distance < 0
                && (self.started || usize::from(distance.unsigned_abs()) >= BUFFER_LIMIT)
            {
                stats.late_or_duplicate += 1;
                return;
            }
        }
        if self.pending.len() >= BUFFER_LIMIT || self.pending.contains_key(&sequence) {
            stats.late_or_duplicate += 1;
            return;
        }
        // A rejected packet must not move the start of a full reorder buffer.
        match self.next_sequence {
            None => {
                self.next_sequence = Some(sequence);
                self.first_arrival = packet.received_at;
            }
            Some(next) if (sequence.wrapping_sub(next) as i16) < 0 => {
                self.next_sequence = Some(sequence);
            }
            _ => {}
        }
        if let Some(timestamp) = self.last_timestamp {
            let elapsed = packet
                .received_at
                .saturating_duration_since(self.last_arrival)
                .as_secs_f64()
                * 1000.0;
            let rtp_ms =
                f64::from(packet.rtp.header.timestamp.wrapping_sub(timestamp) as i32) / 48.0;
            self.jitter_ms += ((elapsed - rtp_ms).abs() - self.jitter_ms) / 16.0;
            // Start one packet earlier only when the following Opus frame is
            // already available for FEC. Keep screen audio on its A/V clock.
            let stable = !is_shared_audio(&packet.participant)
                && self.jitter_ms < 2.5
                && self.missing_run == 0;
            if stable
                && !self.started
                && self.target == START_FRAMES
                && self
                    .next_sequence
                    .is_some_and(|first| sequence == first.wrapping_add(1))
                && rtp_ms == 20.0
                && (8.0..=35.0).contains(&elapsed)
            {
                self.target = 1;
            }
            let desired = if stable {
                1
            } else {
                // Absorb small timer variations within the two-frame reserve.
                let extra = ((self.jitter_ms - 5.0).max(0.0) / 4.0).floor() as usize;
                (START_FRAMES + extra).min(MAX_FRAMES)
            };
            self.target = self.target.max(desired);
            if self.ticks_since_trim >= 50 && desired < self.target {
                self.target -= 1;
                self.ticks_since_trim = 0;
            }
        }
        self.last_arrival = packet.received_at;
        self.last_timestamp = Some(packet.rtp.header.timestamp);
        self.pending.insert(sequence, packet.rtp.payload);
        stats.packets += 1;
        stats.max_jitter_ms = stats.max_jitter_ms.max(self.jitter_ms);
        stats.max_target_ms = stats.max_target_ms.max(self.target as u32 * 20);
    }

    fn render(
        &mut self,
        now: Instant,
        pcm: &mut [f32; FRAME_SAMPLES],
        stats: &mut AudioStats,
    ) -> bool {
        let Some(mut sequence) = self.next_sequence else {
            return false;
        };
        if !self.started {
            if now.saturating_duration_since(self.first_arrival)
                < FRAME_DURATION * self.target as u32
            {
                return false;
            }
            self.started = true;
            self.active_target = self.target;
        }
        self.ticks_since_trim += 1;
        if self.active_target < self.target {
            self.active_target += 1;
            if self.pending.len() < self.active_target {
                stats.rebuffer_frames += 1;
                return self.decoder.decode_float(&[], pcm, false).is_ok();
            }
        }
        if self.ticks_since_trim >= 50
            && self.pending.len() > self.target + 2
            && let Some(extra) = self.pending.remove(&sequence)
        {
            let _ = self.decoder.decode_float(&extra, pcm, false);
            sequence = sequence.wrapping_add(1);
            stats.trimmed += 1;
            self.active_target = self.active_target.saturating_sub(1).max(self.target);
            self.ticks_since_trim = 0;
        }
        let following = sequence.wrapping_add(1);
        self.next_sequence = Some(following);
        if let Some(payload) = self.pending.remove(&sequence) {
            self.missing_run = 0;
            if self.decoder.decode_float(&payload, pcm, false).is_ok() {
                return true;
            }
            stats.invalid += 1;
        }
        stats.missing_frames += 1;
        self.target = self.target.max(START_FRAMES);
        self.ticks_since_trim = 0;
        self.missing_run += 1;
        if self.missing_run > MAX_FRAMES {
            self.reset_playout();
            return false;
        }
        if let Some(next) = self.pending.get(&following) {
            stats.fec_attempts += 1;
            if self.decoder.decode_float(next, pcm, true).is_ok() {
                return true;
            }
        }
        stats.concealed_frames += 1;
        self.decoder.decode_float(&[], pcm, false).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtc::rtp::{header::Header, packet::Packet};

    #[test]
    fn early_playout_requires_contiguous_voice_and_preserves_shared_audio_delay() {
        let start = Instant::now();
        let payload = VoiceEncoder::new()
            .unwrap()
            .encode(&[0.1; FRAME_SAMPLES])
            .unwrap();
        for (participant, second, delay, early) in [
            ("voice", 2, 31, true),
            ("voice", 3, 20, false),
            ("voice", 2, 1, false),
            (crate::video::SHARE_AUDIO_PREFIX, 2, 20, false),
        ] {
            let mut track = Playout::new(start).unwrap();
            let mut stats = AudioStats::default();
            for (sequence_number, ms) in [(1u16, 0), (second, delay)] {
                track.push(
                    VoicePacket {
                        participant: participant.into(),
                        received_at: start + Duration::from_millis(ms),
                        rtp: Packet {
                            header: Header {
                                sequence_number,
                                timestamp: u32::from(sequence_number) * FRAME_SAMPLES as u32,
                                ..Header::default()
                            },
                            payload: payload.clone(),
                        },
                    },
                    &mut stats,
                );
            }
            let mut pcm = [0.; FRAME_SAMPLES];
            assert_eq!(
                track.render(start + Duration::from_millis(32), &mut pcm, &mut stats),
                early
            );
            assert!(track.render(
                start + Duration::from_millis(if early { 52 } else { 40 }),
                &mut pcm,
                &mut stats
            ));
        }
    }

    #[test]
    fn playout_recovers_after_a_gap_without_carrying_over_stale_jitter() {
        let start = Instant::now();
        let mut track = Playout::new(start).unwrap();
        let mut stats = AudioStats::default();
        let payload = VoiceEncoder::new()
            .unwrap()
            .encode(&[0.1; FRAME_SAMPLES])
            .unwrap();
        let packet = |sequence: u16, ms| VoicePacket {
            participant: "remote".into(),
            received_at: start + Duration::from_millis(ms),
            rtp: Packet {
                header: Header {
                    sequence_number: sequence,
                    timestamp: u32::from(sequence) * FRAME_SAMPLES as u32,
                    ..Header::default()
                },
                payload: payload.clone(),
            },
        };
        track.push(packet(1, 0), &mut stats);
        track.push(packet(2, 380), &mut stats);
        assert_eq!(stats.max_target_ms, 120);
        track.push(packet(30, 600), &mut stats);
        track.push(packet(31, 620), &mut stats);
        let mut pcm = [0.0; FRAME_SAMPLES];
        assert!(!track.render(start + Duration::from_millis(619), &mut pcm, &mut stats));
        assert!(track.render(start + Duration::from_millis(620), &mut pcm, &mut stats));
        assert!(track.render(start + Duration::from_millis(640), &mut pcm, &mut stats));
        assert_eq!(stats.missing_frames, 0);
    }

    #[test]
    fn reordered_frames_stay_ordered_and_gain_survives_new_stream_epochs() {
        let start = Instant::now();
        let pcm = std::array::from_fn(|i| (i as f32 * 0.1).sin() * 0.2);
        let mut encoder = VoiceEncoder::new().unwrap();
        let payloads = (0..3)
            .map(|_| encoder.encode(&pcm).unwrap())
            .collect::<Vec<_>>();
        let packet = |id: &str, index: usize, ms| VoicePacket {
            participant: id.into(),
            received_at: start + Duration::from_millis(ms),
            rtp: Packet {
                header: Header {
                    sequence_number: index as u16,
                    timestamp: index as u32 * FRAME_SAMPLES as u32,
                    ..Header::default()
                },
                payload: payloads[index].clone(),
            },
        };
        let mut mixer = Mixer::default();
        mixer.set_gain("alice", 0.0);
        mixer.push(packet("alice/1", 1, 22)).unwrap();
        mixer.push(packet("alice/1", 0, 26)).unwrap();
        mixer.push(packet("alice/1", 1, 28)).unwrap();
        mixer.push(packet("alice/1", 2, 45)).unwrap();
        let now = start + Duration::from_millis(110);
        assert!(mixer.mix(now).iter().all(|sample| *sample == 0.0));
        assert_eq!(mixer.stats().late_or_duplicate, 1);
        assert_eq!(mixer.stats().missing_frames, 0);
        mixer.set_gain("alice", 1.0);
        assert!(
            mixer
                .mix(now + FRAME_DURATION)
                .iter()
                .any(|sample| sample.abs() > 0.01)
        );
        mixer.set_gain("alice", 0.0);
        mixer.mix(start + Duration::from_secs(2));
        mixer.push(packet("alice/2", 0, 2010)).unwrap();
        mixer.push(packet("alice/2", 1, 2030)).unwrap();
        assert!(
            mixer
                .mix(start + Duration::from_millis(2100))
                .iter()
                .all(|sample| *sample == 0.0)
        );
    }
}
