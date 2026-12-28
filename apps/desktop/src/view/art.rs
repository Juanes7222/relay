use iced::{
    Color, Point, Rectangle, Renderer, Theme,
    animation::{Animation, Easing},
    color, mouse,
    time::{Duration, Instant},
    widget::canvas::{self, Frame, Geometry, LineCap, Path, Stroke},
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

enum Art {
    Signal(bool),
    Selection(bool),
    Portrait(usize),
    Speaker(usize, bool, bool),
}

pub fn mark(size: f32, reduce_motion: bool) -> View<'static> {
    canvas::Canvas::new(Art::Signal(reduce_motion))
        .width(size)
        .height(size)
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

fn avatar_seed(id: &str) -> usize {
    id.bytes().fold(0_usize, |seed, b| {
        seed.wrapping_mul(31).wrapping_add(b.into())
    })
}

pub fn speaker(id: &str, speaking: bool, reduce_motion: bool) -> View<'static> {
    canvas::Canvas::new(Art::Speaker(avatar_seed(id), speaking, reduce_motion))
        .width(102)
        .height(102)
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

impl canvas::Program<Message> for Art {
    type State = Option<Motion>;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        _: Rectangle,
        _: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let canvas::Event::Window(iced::window::Event::RedrawRequested(now)) = event else {
            return None;
        };
        let active = match self {
            Self::Signal(false) | Self::Selection(false) => true,
            Self::Speaker(_, speaking, false) => *speaking,
            _ => {
                *state = None;
                return None;
            }
        };
        let motion = state.get_or_insert_with(Motion::default);
        motion.now = *now;
        if motion.active.value() != active {
            motion.active.go_mut(active, *now);
        }
        motion
            .active
            .is_animating(*now)
            .then(canvas::Action::request_redraw)
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let progress = state.as_ref().map_or_else(
            || f32::from(!matches!(self, Self::Speaker(_, false, _))),
            |m| m.active.interpolate(0., 1., m.now),
        );
        match *self {
            Self::Selection(_) => {
                let dy = 2. + 7. * progress;
                stroke(
                    &mut frame,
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
                        &mut frame,
                        (x - half * 0.27, 16.0 + half),
                        (x + half * 0.27, 16.0 - half),
                        6.5,
                        SIGNAL[index],
                    );
                }
            }
            Self::Portrait(seed) => {
                frame.scale(bounds.width / 40.0);
                portrait(&mut frame, seed);
            }
            Self::Speaker(seed, _, _) => {
                let center = frame.center();
                let live = super::colors(theme).live;
                if progress > 0. {
                    frame.fill(
                        &Path::circle(center, 40. + 11. * progress),
                        live.scale_alpha(0.13 * progress),
                    );
                    frame.stroke(
                        &Path::circle(center, 40. + 4. * progress),
                        Stroke::default()
                            .with_color(live.scale_alpha(progress))
                            .with_width(2.5),
                    );
                }
                frame.translate(iced::Vector::new(12., 12.));
                frame.scale(1.95_f32);
                portrait(&mut frame, seed);
            }
        }
        vec![frame.into_geometry()]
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
    fn speaker_redraws_stop_after_the_transition_and_respect_reduced_motion() {
        let start = Instant::now();
        let mut state = None;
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
