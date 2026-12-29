use super::{
    App, Pane, View,
    feedback::{self, Effect},
};
use crate::model::ChatRow;
use iced::{
    animation::{Animation, Easing},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub(super) const FRAME: Duration = Duration::from_millis(16);

const ARRIVAL: Duration = Duration::from_millis(190);

pub(super) fn arrival<'a>(app: &App, id: ChatRow, content: View<'a>, own: bool) -> View<'a> {
    if app.motion_enabled()
        && let Some(start) = app.chat.arrival(id)
        && start.elapsed() < ARRIVAL
    {
        feedback::highlight(content, true, Effect::Arrival { start, own })
    } else {
        content
    }
}

pub(super) fn arrival_remaining(start: Instant, now: Instant) -> f32 {
    let t = now.saturating_duration_since(start).as_secs_f32() / ARRIVAL.as_secs_f32();
    (1. - t).max(0.).powi(2)
}

pub(super) fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

pub(super) fn speech_motion(active: bool) -> Animation<bool> {
    Animation::new(active)
        .duration(Duration::from_millis(270))
        .easing(Easing::Custom(smoothstep))
}

pub(super) const ROOM_ENTRY: Duration = Duration::from_millis(245);
pub(super) const ROOM_EXIT: Duration = Duration::from_millis(185);
pub(super) const NOTICE_DURATION: Duration = Duration::from_millis(2100);

pub(super) fn room_fade(start: Instant, now: Instant, leaving: bool) -> (f32, Option<Instant>) {
    let duration = if leaving { ROOM_EXIT } else { ROOM_ENTRY };
    let elapsed = now.saturating_duration_since(start);
    let progress = smoothstep(elapsed.as_secs_f32() / duration.as_secs_f32());
    let wash = if leaving { progress } else { 1. - progress };
    (wash, (elapsed < duration).then_some(now + FRAME))
}

pub(super) fn notice_frame(start: Instant, now: Instant, animate: bool) -> (f32, Option<Instant>) {
    let end = start + NOTICE_DURATION;
    if now >= end {
        return (1., None);
    }
    if !animate {
        return (0., Some(end));
    }
    if now < start + ROOM_ENTRY {
        room_fade(start, now, false)
    } else if now < end - ROOM_EXIT {
        (0., Some(end - ROOM_EXIT))
    } else {
        room_fade(end - ROOM_EXIT, now, true)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Destination {
    Page(Pane),
    Video(crate::video::Panel),
    Channel(Uuid),
}

pub(super) fn page<'a>(app: &App, body: View<'a>) -> View<'a> {
    feedback::highlight(
        body,
        app.motion_enabled(),
        Effect::Reveal {
            destination: match (app.pane, &app.call) {
                (Pane::Voice, Some(call)) => Destination::Video(call.video.panel),
                _ => Destination::Page(app.pane),
            },
            waiting: false,
        },
    )
}

pub(super) fn history<'a>(app: &App, channel: Uuid, timeline: View<'a>) -> View<'a> {
    feedback::highlight(
        timeline,
        app.motion_enabled(),
        Effect::Reveal {
            destination: Destination::Channel(channel),
            waiting: app.chat.loading && app.chat.lines.is_empty(),
        },
    )
}

#[derive(Default)]
pub(super) struct Reveal {
    destination: Option<Destination>,
    waiting: bool,
    started: Option<Instant>,
    pub remaining: f32,
}

impl Reveal {
    pub fn update(
        &mut self,
        destination: Destination,
        waiting: bool,
        animate: bool,
        now: Instant,
    ) -> bool {
        let previous = self.destination.replace(destination);
        if !animate {
            self.waiting = false;
            self.started = None;
            self.remaining = 0.;
            return false;
        }
        if previous.is_some_and(|old| old != destination) {
            self.waiting = waiting;
            self.started = (!waiting).then_some(now);
        }
        // A delayed cache read must not spend the transition on the loading label.
        if self.waiting && !waiting {
            self.waiting = false;
            self.started = Some(now);
        }
        let Some(start) = self.started else {
            self.remaining = 0.;
            return false;
        };
        let duration = match destination {
            Destination::Channel(_) | Destination::Video(_) => 0.16,
            Destination::Page(_) => 0.20,
        };
        let t = (now.saturating_duration_since(start).as_secs_f32() / duration).min(1.);
        self.remaining = (1. - t).powi(2);
        if t >= 1. {
            self.started = None;
        }
        self.started.is_some()
    }
}

pub(super) struct Drawer {
    pub fraction: f32,
    from: f32,
    target: bool,
    started: Option<Instant>,
}

impl Drawer {
    pub fn new(open: bool) -> Self {
        Self {
            fraction: f32::from(open),
            from: f32::from(open),
            target: open,
            started: None,
        }
    }

    pub fn update(&mut self, open: bool, now: Instant) -> bool {
        if open != self.target {
            self.from = self.fraction;
            self.target = open;
            self.started = Some(now);
        }
        let Some(start) = self.started else {
            return false;
        };
        let distance = f32::from(open) - self.from;
        let duration = 0.21 * distance.abs().sqrt().max(0.35);
        let t = now.saturating_duration_since(start).as_secs_f32() / duration;
        if t >= 1. || distance == 0. {
            *self = Self::new(open);
            return false;
        }
        // Smooth both ends. Reversals start at the last displayed position.
        self.fraction = self.from + distance * t * t * (3. - 2. * t);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_reverses_from_the_visible_position_on_short_pauses() {
        let start = Instant::now();
        let mut motion = speech_motion(false).go(true, start);
        let pause = start + Duration::from_millis(130);
        let level = motion.interpolate(0., 1., pause);
        assert!(level > 0.4 && level < 0.6);
        motion.go_mut(false, pause);
        assert!((motion.interpolate(0., 1., pause) - level).abs() < 0.001);
        let resume = pause + Duration::from_millis(60);
        let fading = motion.interpolate(0., 1., resume);
        assert!(fading > 0. && fading < level);
        motion.go_mut(true, resume);
        assert!((motion.interpolate(0., 1., resume) - fading).abs() < 0.001);
        assert!(!motion.is_animating(resume + Duration::from_millis(300)));
    }

    #[test]
    fn room_fades_have_soft_endpoints_and_no_frames_at_rest() {
        let start = Instant::now();
        for (duration, leaving) in [(ROOM_ENTRY, false), (ROOM_EXIT, true)] {
            let (initial, next) = room_fade(start, start, leaving);
            assert_eq!(next, Some(start + FRAME));
            let (early, _) = room_fade(start, start + duration / 10, leaving);
            assert!((early - initial).abs() < 0.04);
            assert_eq!(
                room_fade(start, start + duration, leaving),
                (1. - initial, None)
            );
        }
    }

    #[test]
    fn room_notice_sleeps_while_readable_and_stops_after_dismissal() {
        let start = Instant::now();
        let end = start + NOTICE_DURATION;
        assert_eq!(notice_frame(start, start, true), (1., Some(start + FRAME)));
        assert_eq!(
            notice_frame(start, start + ROOM_ENTRY, true),
            (0., Some(end - ROOM_EXIT))
        );
        assert_eq!(notice_frame(start, end - ROOM_EXIT / 2, true).0, 0.5);
        assert_eq!(notice_frame(start, end, true), (1., None));
        assert_eq!(notice_frame(start, start, false), (0., Some(end)));
        assert_eq!(notice_frame(start, end, false), (1., None));
    }

    #[test]
    fn message_motion_uses_elapsed_time_and_settles_without_repeating() {
        let start = Instant::now();
        assert_eq!(arrival_remaining(start, start), 1.);
        assert_eq!(arrival_remaining(start, start + ARRIVAL / 2), 0.25);
        assert_eq!(arrival_remaining(start, start + ARRIVAL), 0.);
        assert_eq!(arrival_remaining(start, start + Duration::from_secs(1)), 0.);
    }

    #[test]
    fn history_reveals_the_latest_loaded_channel_once() {
        let start = Instant::now();
        let mut reveal = Reveal::default();
        let mut show = |id, loading, ms| {
            let moving = reveal.update(
                Destination::Channel(Uuid::from_u128(id)),
                loading,
                true,
                start + Duration::from_millis(ms),
            );
            (moving, reveal.remaining)
        };
        assert_eq!(show(1, false, 0), (false, 0.));
        assert_eq!(show(2, true, 10), (false, 0.));
        assert_eq!(show(3, true, 100), (false, 0.));
        assert_eq!(show(3, false, 600), (true, 1.));
        assert_eq!(show(3, false, 680), (true, 0.25));
        assert_eq!(show(3, false, 790), (false, 0.));
        assert_eq!(show(3, true, 900), (false, 0.));
        assert_eq!(show(3, false, 920), (false, 0.));
    }

    #[test]
    fn settings_reveal_stops_on_reduced_motion_and_does_not_replay() {
        let mut reveal = Reveal::default();
        let now = Instant::now();
        let settings = Destination::Page(Pane::Preferences);
        assert!(!reveal.update(Destination::Page(Pane::Chat), false, true, now));
        assert!(reveal.update(settings, false, true, now));
        assert!(!reveal.update(settings, false, false, now));
        assert_eq!(reveal.remaining, 0.);
        assert!(!reveal.update(settings, false, true, now));
    }

    #[test]
    fn drawer_reverses_from_its_current_position_and_comes_to_rest() {
        let now = Instant::now();
        let mut drawer = Drawer::new(true);
        assert!(drawer.update(false, now));
        assert!(drawer.update(false, now + Duration::from_millis(105)));
        assert!((drawer.fraction - 0.5).abs() < 0.001);
        let middle = drawer.fraction;
        assert!(drawer.update(true, now + Duration::from_millis(105)));
        assert_eq!(drawer.fraction, middle);
        assert!(drawer.update(true, now + Duration::from_millis(160)));
        assert!(drawer.fraction > middle && drawer.fraction < 1.);
        assert!(!drawer.update(true, now + Duration::from_millis(300)));
        assert_eq!(drawer.fraction, 1.);
        assert!(drawer.update(false, now + Duration::from_millis(400)));
        assert!(!drawer.update(false, now + Duration::from_millis(640)));
        assert_eq!(drawer.fraction, 0.);
    }
}
