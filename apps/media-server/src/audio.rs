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
const MIN_FRAMES: usize = 2;
const MAX_FRAMES: usize = 6;
const BUFFER_LIMIT: usize = MAX_FRAMES * 2;
const TRACK_IDLE: Duration = Duration::from_secs(1);

pub struct VoiceEncoder {
    encoder: Encoder,
    scratch: [u8; 1275],
}

impl VoiceEncoder {
    pub fn new() -> opus::Result<Self> {
        let mut encoder = Encoder::new(RATE, Channels::Mono, Application::Voip)?;
        encoder.set_bitrate(Bitrate::Bits(40_000))?;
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
}

#[derive(Default)]
pub struct Mixer {
    tracks: HashMap<Arc<str>, Playout>,
    stats: AudioStats,
}

impl Mixer {
    pub fn stats(&self) -> AudioStats {
        self.stats
    }

    pub fn set_gain(&mut self, participant: &str, gain: f32) {
        if gain.is_finite()
            && let Some(track) = self.tracks.get_mut(participant)
        {
            track.gain = gain.clamp(0.0, 2.0);
        }
    }

    pub fn push(&mut self, packet: VoicePacket) -> opus::Result<()> {
        if opus::packet::get_nb_samples(&packet.rtp.payload, RATE).ok() != Some(FRAME_SAMPLES) {
            self.stats.invalid += 1;
            return Ok(());
        }
        let participant = packet.participant.clone();
        if !self.tracks.contains_key(&participant) {
            if self.tracks.len() >= 24 {
                return Ok(());
            }
            self.tracks
                .insert(participant.clone(), Playout::new(packet.received_at)?);
        }
        if let Some(track) = self.tracks.get_mut(&participant) {
            track.push(packet, &mut self.stats);
        }
        Ok(())
    }

    pub fn mix(&mut self, now: Instant) -> [f32; FRAME_SAMPLES] {
        self.tracks
            .retain(|_, track| now.saturating_duration_since(track.last_arrival) < TRACK_IDLE);
        let mut mix = [0.0; FRAME_SAMPLES];
        let mut active = 0_u16;
        for track in self.tracks.values_mut() {
            let mut pcm = [0.0; FRAME_SAMPLES];
            if track.render(now, &mut pcm, &mut self.stats) {
                active += 1;
                for (sum, sample) in mix.iter_mut().zip(pcm) {
                    *sum += sample * track.gain;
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
    gain: f32,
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
            target: MIN_FRAMES,
            active_target: MIN_FRAMES,
            ticks_since_trim: 0,
            missing_run: 0,
            gain: 1.0,
        })
    }

    fn push(&mut self, packet: VoicePacket, stats: &mut AudioStats) {
        let sequence = packet.rtp.header.sequence_number;
        if let Some(next) = self.next_sequence {
            let distance = sequence.wrapping_sub(next) as i16;
            if distance < 0 {
                if self.started || usize::from(distance.unsigned_abs()) >= BUFFER_LIMIT {
                    stats.late_or_duplicate += 1;
                    return;
                }
                self.next_sequence = Some(sequence);
            } else if distance as usize >= BUFFER_LIMIT {
                self.pending.clear();
                self.next_sequence = Some(sequence);
                self.started = false;
                self.first_arrival = packet.received_at;
                self.last_timestamp = None;
                self.missing_run = 0;
                let _ = self.decoder.reset_state();
            }
        } else {
            self.next_sequence = Some(sequence);
            self.first_arrival = packet.received_at;
        }
        if self.pending.len() >= BUFFER_LIMIT || self.pending.contains_key(&sequence) {
            stats.late_or_duplicate += 1;
            return;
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
            let desired =
                (MIN_FRAMES + (self.jitter_ms * 4.0 / 20.0).round() as usize).min(MAX_FRAMES);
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
        self.missing_run += 1;
        if self.missing_run > MAX_FRAMES {
            self.started = false;
            self.next_sequence = None;
            self.pending.clear();
            self.last_timestamp = None;
            self.missing_run = 0;
            let _ = self.decoder.reset_state();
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
