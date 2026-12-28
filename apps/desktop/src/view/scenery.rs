use iced::{
    Color, Fill, Point, Rectangle, Renderer, Size, Theme, color, mouse,
    widget::canvas::{self, Frame, Geometry, Path, Stroke, gradient},
};

use super::{Message, View};

pub fn landscape() -> View<'static> {
    canvas::Canvas::new(Landscape)
        .width(Fill)
        .height(Fill)
        .into()
}

struct Landscape;

impl canvas::Program<Message> for Landscape {
    type State = canvas::Cache;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        vec![state.draw(renderer, bounds.size(), sunset)]
    }
}

fn sunset(frame: &mut Frame) {
    let (w, h) = (frame.width(), frame.height());
    let point = |x: f32, y: f32| Point::new(x * w, y * h);
    let scale = w.min(h * 0.95);
    let horizon = 0.69;
    let sky = gradient::Linear::new(Point::ORIGIN, point(0., horizon))
        .add_stop(0., color!(0x191932))
        .add_stop(0.35, color!(0x523f70))
        .add_stop(0.62, color!(0xba627e))
        .add_stop(0.84, color!(0xff9b75))
        .add_stop(1., color!(0xffd69b));
    frame.fill_rectangle(Point::ORIGIN, Size::new(w, h), sky);
    // Deterministic positions keep the sky still as the window resizes.
    for i in 1..if h < 140. { 22 } else { 110 } {
        let x = (i * 179 % 113) as f32 / 113.;
        let y = (i * i * 47 % 311) as f32 / 740.;
        frame.fill(
            &Path::circle(
                point(x, y),
                if i % 12 == 0 && h > 140. { 1.45 } else { 0.65 },
            ),
            color!(0xffedde).scale_alpha(0.8 - y),
        );
    }
    let sun = point(0.39, 0.54);
    let radius = scale * 0.176;
    for i in 1..=4 {
        let ring = Path::circle(sun, radius * (1. + i as f32 * 0.37));
        frame.fill(&ring, color!(0xffbc88).scale_alpha(0.045));
        frame.stroke(
            &ring,
            Stroke::default().with_color(color!(0xffdcc0).scale_alpha(0.16)),
        );
    }
    frame.fill(
        &Path::circle(sun, radius),
        gradient::Linear::new(
            Point::new(sun.x, sun.y - radius),
            Point::new(sun.x, sun.y + radius),
        )
        .add_stop(0., color!(0xfff1c1))
        .add_stop(1., color!(0xffb274)),
    );

    for (x, y, width) in [
        (0.03, 0.45, 0.22),
        (0.12, 0.464, 0.18),
        (0.65, 0.39, 0.25),
        (0.73, 0.401, 0.12),
        (0.49, 0.508, 0.21),
    ] {
        frame.fill(
            &Path::new(|p| {
                p.move_to(point(x, y));
                p.quadratic_curve_to(point(x + width * 0.6, y - 0.012), point(x + width, y));
                p.close();
            }),
            color!(0xffd0ae).scale_alpha(0.43),
        );
    }
    ridge(
        frame,
        &[0.49, 0.52, 0.57, 0.6, 0.583, 0.55, 0.58, 0.52, 0.51, 0.47],
        color!(0xd77278),
        0.,
    );
    ridge(
        frame,
        &[0.55, 0.56, 0.60, 0.62, 0.63, 0.61, 0.60, 0.55, 0.56, 0.52],
        color!(0xa25373),
        0.,
    );
    ridge(
        frame,
        &[0.59, 0.61, 0.63, 0.65, 0.666, 0.68, 0.65, 0.64, 0.60, 0.57],
        color!(0x734569),
        0.018,
    );
    ridge(
        frame,
        &[0.61, 0.66, 0.689, 0.72, 0.731, 0.74, 0.682, 0.64],
        color!(0x53385e),
        0.033,
    );
    let water = gradient::Linear::new(point(0., horizon), point(0., 1.))
        .add_stop(0., color!(0xffaf8a))
        .add_stop(0.24, color!(0xab6585))
        .add_stop(1., color!(0x373256));
    frame.fill_rectangle(point(0., horizon), Size::new(w, h * (1. - horizon)), water);
    for (x, y) in [(0.32, 0.71), (0.22, 0.731), (0.73, 0.714)] {
        frame.fill(
            &Path::new(|p| {
                let edge = if x > 0.5 { 1. } else { 0. };
                p.move_to(point(edge, y - 0.074));
                p.line_to(point(x, y));
                p.line_to(point(edge, y));
                p.close();
            }),
            color!(0x53385e),
        );
    }
    for i in 0..46 {
        let y = i as f32 * 0.004;
        let x = 0.39 + (i * 47 % 29) as f32 / 230. - 0.063;
        let length = w * (0.02 + (i * 13 % 17) as f32 / 130.);
        frame.fill_rectangle(
            point(x, horizon + y),
            Size::new(length, 1.4),
            color!(0xffdfa0).scale_alpha(0.72 - y * 3.),
        );
    }
    let dark = color!(0x322947);
    // Let the light on the mast echo the circular signal around the sun.
    let foot = point(0.764, 0.716);
    let top = Point::new(foot.x, foot.y - scale * 0.405);
    let mast = Path::new(|p| {
        for side in [-1., 1.] {
            p.move_to(top);
            p.line_to(Point::new(foot.x + scale * 0.024 * side, foot.y));
        }
        for i in 1..8 {
            let y = i as f32 / 8.;
            let dx = scale * 0.024 * y;
            let pos = top.y + (foot.y - top.y) * y;
            p.move_to(Point::new(foot.x - dx, pos));
            p.line_to(Point::new(foot.x + dx, pos));
            p.line_to(Point::new(foot.x - dx, pos + (foot.y - top.y) / 8.));
        }
    });
    frame.stroke(&mast, Stroke::default().with_color(dark).with_width(1.8));
    for r in [0.014, 0.034, 0.062] {
        frame.fill(
            &Path::circle(top, scale * r),
            color!(0xffb48f).scale_alpha(0.25),
        );
    }
    frame.fill(&Path::circle(top, scale * 0.007), color!(0xfff7d7));
    ridge(
        frame,
        &[0.88, 0.85, 0.817, 0.80, 0.775, 0.705, 0.699, 0.66, 0.61],
        dark,
        0.04,
    );
    ridge(
        frame,
        &[0.693, 0.75, 0.836, 0.891, 0.913, 0.90, 0.848, 0.81, 0.743],
        color!(0x211e37),
        0.113,
    );
    ridge(
        frame,
        &[0.82, 0.89, 0.93, 0.95, 0.96, 0.91, 0.887, 0.84],
        color!(0x151527),
        0.19,
    );
}

fn ridge(frame: &mut Frame, heights: &[f32], ink: Color, trees: f32) {
    let (w, h) = (frame.width(), frame.height());
    let path = Path::new(|p| {
        p.move_to(Point::new(0., h));
        for i in 0..=160 {
            let x = i as f32 / 160.;
            let t = x * (heights.len() - 1) as f32;
            let j = (t as usize).min(heights.len() - 2);
            let noise = (i * i * 43 % 31) as f32 / 31.;
            let y =
                h * (heights[j] + (heights[j + 1] - heights[j]) * (t - j as f32) + noise * 0.007);
            p.line_to(Point::new(x * w, y));
            if trees > 0. {
                let edge = (x * 2. - 1.).abs();
                let size = trees * w.min(h) * (0.12 + edge * edge) * (0.35 + noise);
                for (dx, dy) in [
                    (-0.17, 0.),
                    (-0.08, 0.32),
                    (-0.14, 0.28),
                    (-0.05, 0.59),
                    (-0.09, 0.55),
                    (0., 1.),
                    (0.09, 0.55),
                    (0.05, 0.59),
                    (0.14, 0.28),
                    (0.08, 0.32),
                    (0.17, 0.),
                ] {
                    p.line_to(Point::new(x * w + dx * size, y - dy * size));
                }
                p.line_to(Point::new(x * w, y));
            }
        }
        p.line_to(Point::new(w, h));
        p.close();
    });
    frame.fill(&path, ink);
}
