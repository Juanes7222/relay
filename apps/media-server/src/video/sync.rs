use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use rtc::rtcp::{Packet, sender_report::SenderReport};

use super::VideoFrame;

#[derive(Clone, Copy)]
pub(super) struct RtpClock {
    rtp: u32,
    ntp: u64,
}

impl RtpClock {
    pub fn report(packets: &[Box<dyn Packet>]) -> Option<Self> {
        packets.iter().find_map(|packet| {
            let report = packet.as_any().downcast_ref::<SenderReport>()?;
            Some(Self {
                rtp: report.rtp_time,
                ntp: report.ntp_time,
            })
        })
    }

    fn ntp_at(self, timestamp: u32, clock_rate: i64) -> u64 {
        let ticks = i64::from(timestamp.wrapping_sub(self.rtp) as i32);
        self.ntp.wrapping_add_signed((ticks << 32) / clock_rate)
    }
}

#[derive(Clone, Default)]
pub struct AvSync(Arc<Mutex<HashMap<u64, Weak<AudioClock>>>>);

#[derive(Default)]
pub(crate) struct AudioClock(Mutex<AudioSample>);

#[derive(Default)]
struct AudioSample {
    mapping: Option<RtpClock>,
    arrival: Option<(u32, Instant)>,
}

impl AudioClock {
    pub(crate) fn packet(&self, timestamp: u32, at: Instant) {
        if let Ok(mut clock) = self.0.lock()
            && clock
                .arrival
                .is_none_or(|(old, _)| timestamp.wrapping_sub(old) as i32 > 0)
        {
            clock.arrival = Some((timestamp, at));
        }
    }

    pub(crate) fn report(&self, packets: &[Box<dyn Packet>]) {
        if let Ok(mut clock) = self.0.lock()
            && let Some(mapping) = RtpClock::report(packets)
        {
            clock.mapping = Some(mapping);
        }
    }
}

impl AvSync {
    pub(crate) fn track(&self, id: u64) -> Arc<AudioClock> {
        let clock = Arc::new(AudioClock::default());
        if let Ok(mut tracks) = self.0.lock() {
            tracks.retain(|_, track| track.strong_count() > 0);
            tracks.insert(id, Arc::downgrade(&clock));
        }
        clock
    }

    /// Estimate the frame's presentation deadline against the paired Opus playout buffer.
    pub fn presentation_delay(
        &self,
        id: u64,
        frame: &VideoFrame,
        audio_buffer: Duration,
    ) -> Duration {
        let Some(audio) = self.0.lock().ok().and_then(|map| map.get(&id)?.upgrade()) else {
            return Duration::ZERO;
        };
        let Ok(anchor) = audio.0.lock() else {
            return Duration::ZERO;
        };
        let Some((timestamp, arrival)) = anchor.arrival else {
            return Duration::ZERO;
        };
        if arrival.elapsed() > Duration::from_millis(350) {
            return Duration::ZERO;
        }
        let video_time = frame
            .clock
            .map(|clock| clock.ntp_at(frame.rtp_timestamp, 90_000));
        let audio_time = anchor.mapping.map(|clock| clock.ntp_at(timestamp, 48_000));
        let estimated_at = video_time
            .zip(audio_time)
            .and_then(|(video, audio)| {
                let offset = video.wrapping_sub(audio) as i64;
                let magnitude =
                    Duration::from_secs_f64(offset.unsigned_abs() as f64 / (1u64 << 32) as f64);
                if magnitude > Duration::from_millis(180) {
                    return None;
                }
                if offset >= 0 {
                    arrival.checked_add(magnitude)
                } else {
                    arrival.checked_sub(magnitude)
                }
            })
            .unwrap_or(frame.arrived);
        (estimated_at + audio_buffer.min(Duration::from_millis(120)))
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(100))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_uses_the_track_clock_and_handles_rtp_wrap() {
        let clock = RtpClock {
            rtp: u32::MAX - 719,
            ntp: 5 << 32,
        };
        assert_eq!(clock.ntp_at(47_280, 48_000), 6 << 32);
        assert_eq!(clock.ntp_at(clock.rtp - 90_000, 90_000), 4 << 32);
    }
}
