use std::time::{Duration, Instant};

/// Advance from the previous deadline so a slightly early callback does not
/// halve the frame rate. Discard missed slots instead of encoding a backlog.
#[derive(Default)]
pub(super) struct Cadence {
    next: Option<(Instant, Duration)>,
}

impl Cadence {
    pub(super) fn due(&mut self, now: Instant, interval: Duration) -> bool {
        let deadline = match self.next {
            Some((next, previous)) if previous == interval => next,
            _ => now,
        };
        // A late 60 Hz callback can be followed by an on-time frame just
        // 12 ms later. Keep the original clock so early frames never grant
        // extra slots. Slower preview and bandwidth caps stay conservative.
        let tolerance = if interval <= Duration::from_millis(17) {
            interval / 3
        } else {
            Duration::from_millis(2)
        };
        if deadline.saturating_duration_since(now) > tolerance {
            return false;
        }
        let next = if now.saturating_duration_since(deadline) >= interval {
            now + interval
        } else {
            deadline + interval
        };
        self.next = Some((next, interval));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sixty_hz_recovers_from_callback_jitter_without_oversampling_fast_displays() {
        let interval = Duration::from_secs_f64(1.0 / 60.);
        let start = Instant::now();
        let mut cadence = Cadence::default();
        for i in 0..180 {
            let early = if i % 3 == 1 {
                Duration::from_millis(4)
            } else {
                Duration::ZERO
            };
            assert!(cadence.due(start + interval * i - early, interval));
        }
        for hz in [90, 120, 144, 240] {
            let mut cadence = Cadence::default();
            let count = (0..hz * 10)
                .filter(|&i| {
                    cadence.due(
                        start + Duration::from_secs_f64(f64::from(i) / f64::from(hz)),
                        interval,
                    )
                })
                .count();
            assert!(
                (599..=601).contains(&count),
                "{hz} Hz delivered {count} frames"
            );
        }
    }

    #[test]
    fn scheduler_jitter_does_not_halve_sixty_fps_or_build_up_debt() {
        let mut cadence = Cadence::default();
        let start = Instant::now();
        let interval = Duration::from_secs_f64(1.0 / 60.);
        for i in 0..120 {
            let at = start + interval * i + Duration::from_millis(u64::from(i % 2));
            assert!(cadence.due(at, interval));
            assert!(!cadence.due(at + Duration::from_millis(5), interval));
        }
        let resumed = start + Duration::from_secs(4);
        assert!(cadence.due(resumed, interval));
        assert!(!cadence.due(resumed, interval));
        assert!(cadence.due(resumed, interval * 2));
    }
}
