use iced::{
    Color, Fill, Point, Rectangle, Renderer, Theme,
    animation::{Animation, Easing},
    color, mouse,
    time::{Duration, Instant},
    widget::{
        canvas::{self, Frame, Geometry, LineCap, Path, Stroke},
        stack,
    },
};

use super::{Message, View};

const SIGNAL: [Color; 3] = [color!(0xff817b), color!(0xff9b6d), color!(0xffc580)];
const PAIRS: [(Color, Color); 6] = [
    (color!(0xffc683), color!(0xee845f)),
    (color!(0xc9b7ff), color!(0x9275db)),
    (color!(0x9ae1d6), color!(0x53b4ac)),
    (color!(0xffb1c2), color!(0xe36f96)),
    (color!(0xa7cffa), color!(0x638ed5)),
    (color!(0xe1e899), color!(0xb2bd61)),
];

#[derive(Clone, Copy, PartialEq)]
enum Art {
    Advance,
    Plane { ready: bool, animate: bool },
    Disclosure { open: bool, animate: bool },
    Signal(bool),
    Selection(bool),
    Saved(bool),
    Portrait(usize),
    Speaker(usize, bool, bool),
}

pub fn with_arrow<'a>(button: impl Into<View<'a>>, animate: bool) -> View<'a> {
    let button = button.into();
    if !animate {
        return button;
    }
    stack![
        button,
        canvas::Canvas::new(Art::Advance).width(Fill).height(Fill)
    ]
    .into()
}

pub fn plane(ready: bool, animate: bool) -> View<'static> {
    canvas::Canvas::new(Art::Plane { ready, animate })
        .width(42)
        .height(42)
        .into()
}

pub fn disclosure(open: bool, animate: bool) -> View<'static> {
    canvas::Canvas::new(Art::Disclosure { open, animate })
        .width(15)
        .height(18)
        .into()
}

pub fn mark(size: f32, reduce_motion: bool) -> View<'static> {
    canvas::Canvas::new(Art::Signal(reduce_motion))
        .width(size)
        .height(size)
        .into()
}

pub fn saved(animate: bool) -> View<'static> {
    canvas::Canvas::new(Art::Saved(animate))
        .width(20)
        .height(20)
        .into()
}

pub fn selection(reduce_motion: bool) -> View<'static> {
    canvas::Canvas::new(Art::Selection(reduce_motion))
        .width(5)
        .height(22)
        .into()
}

pub fn avatar(id: &str, size: f32) -> View<'static> {
    let seed = avatar_seed(id);
    canvas::Canvas::new(Art::Portrait(seed))
        .width(size)
        .height(size)
        .into()
}

pub(super) fn avatar_seed(id: &str) -> usize {
    id.bytes().fold(0_usize, |seed, b| {
        seed.wrapping_mul(31).wrapping_add(b.into())
    })
}

pub(crate) fn avatar_color(id: &str) -> Color {
    PAIRS[avatar_seed(id) % PAIRS.len()].1
}

pub fn speaker(id: &str, speaking: bool, reduce_motion: bool) -> View<'static> {
    canvas::Canvas::new(Art::Speaker(avatar_seed(id), speaking, reduce_motion))
        .width(174)
        .height(94)
        .into()
}

struct Motion {
    active: Animation<bool>,
    now: Instant,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            active: Animation::new(false)
                .duration(Duration::from_millis(190))
                .easing(Easing::EaseOutCubic),
            now: Instant::now(),
        }
    }
}

#[derive(Default)]
struct ArtState {
    motion: Option<Motion>,
    cache: canvas::Cache,
    key: std::cell::Cell<Option<(Art, f32, Color)>>,
}

impl canvas::Program<Message> for Art {
    type State = ArtState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let canvas::Event::Window(iced::window::Event::RedrawRequested(now)) = event else {
            return None;
        };
        let active = match self {
            Self::Advance
            | Self::Plane {
                ready: true,
                animate: true,
            } => cursor.is_over(bounds),
            Self::Disclosure {
                open,
                animate: true,
            } => *open,
            Self::Signal(false) | Self::Selection(false) | Self::Saved(true) => true,
            Self::Speaker(_, speaking, false) => *speaking,
            _ => {
                state.motion = None;
                return None;
            }
        };
        let motion = state.motion.get_or_insert_with(|| match self {
            Self::Speaker(..) => Motion {
                active: super::transition::speech_motion(false),
                now: *now,
            },
            _ => Motion::default(),
        });
        motion.now = *now;
        if motion.active.value() != active {
            motion.active.go_mut(active, *now);
        }
        motion
            .active
            .is_animating(*now)
            .then(|| canvas::Action::request_redraw_at(*now + super::transition::FRAME))
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let progress = state.motion.as_ref().map_or_else(
            || match self {
                Self::Disclosure { open, .. } => f32::from(*open),
                Self::Speaker(_, false, _) | Self::Advance | Self::Plane { .. } => 0.,
                _ => 1.,
            },
            |m| m.active.interpolate(0., 1., m.now),
        );
        if matches!(self, Self::Advance) && progress <= 0. {
            return Vec::new();
        }
        // Reuse unchanged geometry so Tiny Skia can skip other avatars on every voice frame.
        let key = (*self, progress, super::colors(theme).base);
        if state.key.replace(Some(key)) != Some(key) {
            state.cache.clear();
        }
        vec![state.cache.draw(renderer, bounds.size(), |frame| {
            self.paint(frame, theme, bounds, progress);
        })]
    }
}

impl Art {
    fn paint(&self, frame: &mut Frame, theme: &Theme, bounds: Rectangle, progress: f32) {
        match *self {
            Self::Plane { ready, .. } => {
                let ink = if ready {
                    color!(0x342134)
                } else {
                    super::colors(theme).muted
                };
                paper_plane(frame, ink, progress);
            }
            Self::Advance => {
                let x = bounds.width - 26. + 6. * progress;
                let y = bounds.height * 0.5;
                let ink = super::colors(theme).accent.scale_alpha(progress);
                stroke(frame, (x - 12., y), (x, y), 1.6, ink);
                for dy in [-5., 5.] {
                    stroke(frame, (x - 5., y + dy), (x, y), 1.6, ink);
                }
            }
            Self::Disclosure { open, .. } => {
                let colors = super::colors(theme);
                let ink = if open { colors.accent } else { colors.muted };
                let dy = 2.25 * (1. - 2. * progress);
                for x in [3., 12.] {
                    stroke(frame, (x, 9. - dy), (7.5, 9. + dy), 1.65, ink);
                }
            }
            Self::Saved(_) => {
                let ink = super::colors(theme).live;
                frame.fill(
                    &Path::circle(Point::new(10., 10.), 10.),
                    ink.scale_alpha(0.14),
                );
                let first = (progress * 3.).min(1.) * 3.;
                stroke(frame, (5., 10.), (5. + first, 10. + first), 1.9, ink);
                let last = (progress * 3. - 1.).max(0.) * 3.5;
                if last > 0. {
                    stroke(frame, (8., 13.), (8. + last, 13. - last), 1.9, ink);
                }
            }
            Self::Selection(_) => {
                let dy = 2. + 7. * progress;
                stroke(
                    frame,
                    (2.5, 11. - dy),
                    (2.5, 11. + dy),
                    3.,
                    super::colors(theme).accent,
                );
            }
            Self::Signal(_) => {
                frame.scale(bounds.width / 32.0);
                for (index, (x, half)) in [(7.0, 4.0), (16.0, 11.0), (25.0, 6.0)]
                    .into_iter()
                    .enumerate()
                {
                    let half = half * (0.35 + 0.65 * progress);
                    stroke(
                        frame,
                        (x - half * 0.27, 16.0 + half),
                        (x + half * 0.27, 16.0 - half),
                        6.5,
                        SIGNAL[index],
                    );
                }
            }
            Self::Portrait(seed) => {
                frame.scale(bounds.width / 40.0);
                portrait(frame, seed);
            }
            Self::Speaker(seed, _, _) => {
                voice_portrait(frame, seed, super::colors(theme).live, progress)
            }
        }
    }
}

fn voice_portrait(frame: &mut Frame, seed: usize, live: Color, progress: f32) {
    let center = frame.center();
    let tint = PAIRS[seed % PAIRS.len()].1;
    frame.fill(&Path::circle(center, 39.), tint.scale_alpha(0.12));
    if progress > 0. {
        let halo = Path::circle(center, 39. + 6. * progress);
        frame.fill(&halo, live.scale_alpha(0.10 * progress));
        frame.stroke(
            &Path::circle(center, 35. + 3.5 * progress),
            Stroke::default()
                .with_color(live.scale_alpha(0.92 * progress))
                .with_width(2.),
        );
    }
    // A short ripple moves out from the portrait, then settles. No level polling.
    for (i, height) in [3., 7., 11., 6., 8., 4., 1.5].into_iter().enumerate() {
        let (reveal, half) = wave_bar(progress, i, height);
        let mix = |a, b| a + (b - a) * reveal;
        let ink = Color::from_rgba(
            mix(tint.r, live.r),
            mix(tint.g, live.g),
            mix(tint.b, live.b),
            0.22 + (0.68 - i as f32 * 0.04) * reveal,
        );
        for side in [-1., 1.] {
            let x = center.x + side * (49. + 5.5 * i as f32 + 1.5 * reveal);
            stroke(frame, (x, center.y - half), (x, center.y + half), 2.5, ink);
        }
    }
    frame.translate(iced::Vector::new(center.x - 34., center.y - 34.));
    frame.scale(1.7_f32);
    portrait(frame, seed);
}

fn wave_bar(progress: f32, index: usize, height: f32) -> (f32, f32) {
    let t = ((progress - index as f32 * 0.07) / 0.58).clamp(0., 1.);
    let reveal = super::transition::smoothstep(t);
    let crest = 4. * reveal * (1. - reveal);
    (reveal, 0.15 + height * reveal + 2.8 * crest)
}

fn paper_plane(frame: &mut Frame, ink: Color, progress: f32) {
    // Use the optical center of the folded wings, independent of font metrics.
    let center = frame.center();
    frame.translate(iced::Vector::new(
        center.x + 1.5 * progress,
        center.y - 1.5 * progress,
    ));
    let wings = Path::new(|p| {
        p.move_to(Point::new(8.7, -9.9));
        p.quadratic_curve_to(Point::new(10.8, -10.8), Point::new(9.9, -8.7));
        p.line_to(Point::new(3.1, 9.6));
        p.quadratic_curve_to(Point::new(2.4, 11.3), Point::new(1.5, 9.7));
        p.line_to(Point::new(-1.6, 2.6));
        p.line_to(Point::new(5.1, -5.1));
        p.line_to(Point::new(-2.6, 1.6));
        p.line_to(Point::new(-9.7, -1.5));
        p.quadratic_curve_to(Point::new(-11.3, -2.4), Point::new(-9.6, -3.1));
        p.close();
    });
    frame.fill(&wings, ink);
    if progress > 0. {
        for (x, y, length) in [(-5., 4., 4.), (-3., 8., 2.5)] {
            stroke(
                frame,
                (x, y),
                (x - length * progress, y + length * progress),
                1.6,
                ink.scale_alpha(0.85 * progress),
            );
        }
    }
}

fn stroke(frame: &mut Frame, a: (f32, f32), b: (f32, f32), width: f32, color: Color) {
    frame.stroke(
        &Path::line(a.into(), b.into()),
        Stroke::default()
            .with_width(width)
            .with_color(color)
            .with_line_cap(LineCap::Round),
    );
}

fn portrait(frame: &mut Frame, seed: usize) {
    let (fur, sky) = PAIRS[seed % PAIRS.len()];
    let ink = color!(0x302438);
    frame.fill(&Path::circle(Point::new(20., 20.), 20.), sky);
    let face = Path::new(|p| {
        p.move_to(Point::new(5., 28.));
        match (seed / 6) % 3 {
            0 => {
                p.line_to(Point::new(9., 8.));
                p.line_to(Point::new(17., 13.));
                p.line_to(Point::new(23., 13.));
                p.line_to(Point::new(31., 8.));
                p.line_to(Point::new(35., 28.));
            }
            1 => p.bezier_curve_to(
                Point::new(5., 3.),
                Point::new(35., 3.),
                Point::new(35., 28.),
            ),
            _ => {
                p.bezier_curve_to(Point::new(3., 9.), Point::new(9., 4.), Point::new(16., 12.));
                p.line_to(Point::new(24., 12.));
                p.bezier_curve_to(
                    Point::new(31., 4.),
                    Point::new(37., 9.),
                    Point::new(35., 28.),
                );
            }
        }
        p.bezier_curve_to(
            Point::new(35., 39.),
            Point::new(5., 39.),
            Point::new(5., 28.),
        );
        p.close();
    });
    frame.fill(&face, fur);
    let shift = ((seed / 18) % 5) as f32 - 2.;
    for x in [14. + shift, 26. + shift] {
        stroke(frame, (x, 21.), (x, 23.5), 3., ink);
    }
    let smile = Path::new(|p| {
        p.move_to(Point::new(18. + shift, 26.));
        p.quadratic_curve_to(Point::new(20. + shift, 29.), Point::new(22. + shift, 26.));
    });
    frame.stroke(
        &smile,
        Stroke::default()
            .with_width(1.6)
            .with_color(ink)
            .with_line_cap(LineCap::Round),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::widget::canvas::Program;

    #[test]
    fn saved_check_finishes_once_and_skips_motion_when_disabled() {
        let mut state = ArtState::default();
        let start = Instant::now();
        let mut redraw = |animate, ms| {
            Art::Saved(animate)
                .update(
                    &mut state,
                    &canvas::Event::Window(iced::window::Event::RedrawRequested(
                        start + Duration::from_millis(ms),
                    )),
                    Rectangle::with_size(iced::Size::new(20., 20.)),
                    mouse::Cursor::Unavailable,
                )
                .is_some()
        };
        assert!(!redraw(false, 0));
        assert!(redraw(true, 10));
        assert!(!redraw(true, 220));
        assert!(!redraw(true, 250));
    }

    #[test]
    fn button_arrow_only_requests_frames_while_entering_or_leaving() {
        let start = Instant::now();
        let mut state = ArtState::default();
        let bounds = Rectangle::with_size(iced::Size::new(392., 48.));
        let mut redraw = |cursor, ms| {
            Art::Advance
                .update(
                    &mut state,
                    &canvas::Event::Window(iced::window::Event::RedrawRequested(
                        start + Duration::from_millis(ms),
                    )),
                    bounds,
                    cursor,
                )
                .is_some()
        };
        let inside = mouse::Cursor::Available(bounds.center());
        assert!(!redraw(mouse::Cursor::Unavailable, 0));
        assert!(redraw(inside, 10));
        assert!(!redraw(inside, 300));
        assert!(redraw(mouse::Cursor::Unavailable, 320));
        assert!(!redraw(mouse::Cursor::Unavailable, 600));
    }

    #[test]
    fn send_plane_only_animates_when_a_message_can_be_sent() {
        let mut state = ArtState::default();
        let bounds = Rectangle::with_size(iced::Size::new(42., 42.));
        let start = Instant::now();
        let mut redraw = |ready, animate, ms| {
            Art::Plane { ready, animate }
                .update(
                    &mut state,
                    &canvas::Event::Window(iced::window::Event::RedrawRequested(
                        start + Duration::from_millis(ms),
                    )),
                    bounds,
                    mouse::Cursor::Available(bounds.center()),
                )
                .is_some()
        };
        assert!(!redraw(false, true, 0));
        assert!(redraw(true, true, 10));
        assert!(!redraw(true, true, 230));
        assert!(!redraw(false, true, 240));
        assert!(!redraw(true, false, 250));
    }

    #[test]
    fn wave_travels_outward_and_settles_at_the_declared_height() {
        let inner = wave_bar(0.3, 0, 5.);
        let outer = wave_bar(0.3, 6, 5.);
        assert!(inner.0 > 0.5 && inner.1 > outer.1);
        assert_eq!(outer, wave_bar(0., 6, 5.));
        for index in 0..7 {
            let (visibility, height) = wave_bar(1., index, 5.);
            assert!((visibility - 1.).abs() < 0.001);
            assert!((height - 5.15).abs() < 0.001);
        }
    }

    #[test]
    fn speaker_redraws_stop_after_the_transition_and_respect_reduced_motion() {
        let start = Instant::now();
        let mut state = ArtState::default();
        let mut redraw = |speaking, reduced, ms| {
            Art::Speaker(1, speaking, reduced)
                .update(
                    &mut state,
                    &canvas::Event::Window(iced::window::Event::RedrawRequested(
                        start + Duration::from_millis(ms),
                    )),
                    Rectangle::with_size(iced::Size::new(102., 102.)),
                    mouse::Cursor::Unavailable,
                )
                .is_some()
        };
        assert!(!redraw(false, false, 0));
        assert!(redraw(true, false, 20));
        assert!(!redraw(true, false, 300));
        assert!(redraw(false, false, 320));
        assert!(!redraw(false, false, 600));
        assert!(!redraw(true, true, 620));
    }
}
