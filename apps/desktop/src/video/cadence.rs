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
        if deadline.saturating_duration_since(now) > Duration::from_millis(2) {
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
