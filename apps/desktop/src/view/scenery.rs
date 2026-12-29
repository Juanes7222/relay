use std::f32::consts::{PI, TAU};

use iced::{
    Color, Fill, Font, Point, Rectangle, Renderer, Size, Theme,
    advanced::{
        graphics::geometry::Renderer as _,
        renderer::{Headless, Renderer as _},
    },
    color, mouse,
    time::{Duration, Instant},
    widget::{
        canvas::{self, Frame, Geometry, Path, Stroke, gradient},
        image, stack,
    },
    window,
};

use super::{Message, View};

pub fn landscape(animate: bool) -> View<'static> {
    // Keep the backdrop below the moving paths. Tiny Skia draws images last within a layer.
    stack![
        canvas::Canvas::new(Backdrop).width(Fill).height(Fill),
        canvas::Canvas::new(Landscape { animate })
            .width(Fill)
            .height(Fill),
    ]
    .clip(true)
    .into()
}

pub(super) fn station(compact: bool) -> View<'static> {
    let scale = if compact { 0.55 } else { 1. };
    canvas::Canvas::new(Station)
        .width(288. * scale)
        .height(148. * scale)
        .into()
}

struct Station;

impl canvas::Program<Message> for Station {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        frame.scale(bounds.width / 288.);
        let dark = super::colors(theme).base == super::NIGHT.base;
        let ink = if dark {
            color!(0xb9afe9)
        } else {
            color!(0x393456)
        };
        let sun = Point::new(138., 81.);
        for radius in [56., 66.] {
            frame.stroke(
                &Path::circle(sun, radius),
                Stroke::default()
                    .with_width(1.)
                    .with_color(color!(0xff9b6d).scale_alpha(0.35)),
            );
        }
        frame.fill(
            &Path::circle(sun, 46.),
            gradient::Linear::new(Point::new(138., 35.), Point::new(138., 120.))
                .add_stop(0., color!(0xff817b))
                .add_stop(0.82, color!(0xffd183)),
        );
        let line = |f: &mut Frame, a, b, width, color| {
            f.stroke(
                &Path::line(a, b),
                Stroke::default()
                    .with_width(width)
                    .with_color(color)
                    .with_line_cap(canvas::LineCap::Round),
            );
        };
        for (x, y, w) in [
            (44., 69., 66.),
            (54., 76., 23.),
            (145., 54., 48.),
            (173., 48., 29.),
        ] {
            line(
                &mut frame,
                Point::new(x, y),
                Point::new(x + w, y),
                3.,
                if dark {
                    color!(0xfcc5ba)
                } else {
                    color!(0xffdfcd)
                },
            );
        }
        for (x, y, h) in [
            (50., 37., 4.),
            (248., 81., 5.),
            (164., 14., 3.),
            (80., 51., 2.),
            (229., 21., 2.),
        ] {
            line(
                &mut frame,
                Point::new(x - h, y),
                Point::new(x + h, y),
                1.5,
                ink,
            );
            line(
                &mut frame,
                Point::new(x, y - h),
                Point::new(x, y + h),
                1.5,
                ink,
            );
        }
        for (color, points) in [
            (
                color!(0xc2b0e7),
                [
                    (25., 119.),
                    (73., 91.),
                    (108., 102.),
                    (153., 83.),
                    (215., 108.),
                    (254., 120.),
                ],
            ),
            (
                color!(0x8879be),
                [
                    (12., 124.),
                    (62., 103.),
                    (112., 117.),
                    (197., 90.),
                    (229., 102.),
                    (276., 124.),
                ],
            ),
            (
                color!(0x403960),
                [
                    (25., 125.),
                    (59., 112.),
                    (135., 123.),
                    (184., 111.),
                    (219., 107.),
                    (266., 125.),
                ],
            ),
        ] {
            frame.fill(
                &Path::new(|p| {
                    p.move_to(Point::new(points[0].0, points[0].1));
                    for (x, y) in &points[1..] {
                        p.line_to(Point::new(*x, *y));
                    }
                    p.close();
                }),
                color,
            );
        }
        for (x, y, h) in [
            (60., 114., 26.),
            (73., 117., 18.),
            (209., 111., 21.),
            (220., 111., 30.),
            (233., 117., 19.),
        ] {
            frame.fill(
                &Path::new(|p| {
                    p.move_to(Point::new(x, y - h));
                    p.line_to(Point::new(x - 6., y));
                    p.line_to(Point::new(x + 6., y));
                    p.close();
                }),
                color!(0x403960),
            );
        }
        let beacon = Point::new(196., 47.);
        for side in [-1., 1.] {
            line(
                &mut frame,
                beacon,
                Point::new(196. + side * 8., 103.),
                3.,
                ink,
            );
            for radius in [12., 20., 28.] {
                let arc = Path::new(|p| {
                    for step in -10..=10 {
                        let angle = step as f32 * 0.075;
                        let point = Point::new(
                            beacon.x + side * radius * angle.cos(),
                            beacon.y + radius * angle.sin(),
                        );
                        if step == -10 {
                            p.move_to(point);
                        } else {
                            p.line_to(point);
                        }
                    }
                });
                frame.stroke(
                    &arc,
                    Stroke::default()
                        .with_color(ink)
                        .with_width(2.)
                        .with_line_cap(canvas::LineCap::Round),
                );
            }
        }
        line(
            &mut frame,
            Point::new(190., 88.),
            Point::new(202., 88.),
            2.,
            ink,
        );
        frame.fill(&Path::circle(beacon, 5.), color!(0xff817b));
        vec![frame.into_geometry()]
    }
}

struct Backdrop;

impl canvas::Program<Message> for Backdrop {
    type State = canvas::Cache;

    fn draw(
        &self,
        cache: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        vec![cache.draw(renderer, bounds.size(), |frame| rasterize(frame, sunset))]
    }
}

// A geometry cache alone still rasterizes every tree on each redraw. Store pixels
// for the current size only, with a bounded resolution on very large displays.
fn rasterize(frame: &mut Frame, paint: fn(&mut Frame)) {
    let size = frame.size();
    // The small sidebar illustration is static and needs no pixel buffers.
    if size.height < 140. {
        paint(frame);
        return;
    }
    let scale = (1_200_000. / (size.width * size.height)).sqrt().min(1.);
    let pixels = Size::new(
        (size.width * scale).ceil() as u32,
        (size.height * scale).ceil() as u32,
    );
    let mut renderer = Renderer::new(Font::DEFAULT, 16.into());
    renderer.reset(Rectangle::with_size(size));
    let mut source = Frame::new(&renderer, size);
    source.scale(scale);
    paint(&mut source);
    renderer.draw_geometry(source.into_geometry());
    let mut data = renderer.screenshot(pixels, 1., Color::TRANSPARENT);
    // Tiny Skia returns premultiplied pixels. Image handles accept straight RGBA.
    for pixel in data.chunks_exact_mut(4) {
        let alpha = u16::from(pixel[3]);
        if (1..255).contains(&alpha) {
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    let handle = image::Handle::from_rgba(pixels.width, pixels.height, data);
    let bounds = Size::new(pixels.width as f32 / scale, pixels.height as f32 / scale);
    frame.draw_image(Rectangle::with_size(bounds), &handle);
}

struct Landscape {
    animate: bool,
}

const FRAME_INTERVAL: Duration = Duration::from_millis(80);
const HORIZON: f32 = 0.69;
const SUN_X: f32 = 0.39;
const HILLS: Color = color!(0x322947);

#[derive(Default)]
struct Scene {
    lights: canvas::Cache,
    foreground: canvas::Cache,
    unfocused: bool,
    last_frame: Option<Instant>,
    elapsed: Duration,
}

impl canvas::Program<Message> for Landscape {
    type State = Scene;

    fn update(
        &self,
        scene: &mut Scene,
        event: &canvas::Event,
        _: Rectangle,
        _: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let canvas::Event::Window(event) = event else {
            return None;
        };
        match event {
            window::Event::Unfocused => {
                scene.unfocused = true;
                scene.last_frame = None;
                None
            }
            window::Event::Focused => {
                scene.unfocused = false;
                self.animate.then(canvas::Action::request_redraw)
            }
            window::Event::RedrawRequested(now) if self.animate && !scene.unfocused => {
                // Other widgets may redraw faster. Only rebuild the lights at our own cadence.
                let last = *scene.last_frame.get_or_insert(*now);
                let delta = now.saturating_duration_since(last);
                if delta < FRAME_INTERVAL {
                    return Some(canvas::Action::request_redraw_at(last + FRAME_INTERVAL));
                }
                scene.elapsed += delta.min(FRAME_INTERVAL * 2);
                scene.last_frame = Some(*now);
                scene.lights.clear();
                Some(canvas::Action::request_redraw_at(*now + FRAME_INTERVAL))
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        vec![
            state.lights.draw(renderer, size, |frame| {
                let seconds = state.elapsed.as_secs_f32();
                let scale = size.width.min(size.height * 0.95);
                stars(frame, scale, seconds);
                meteors(frame, scale, self.animate.then_some(seconds));
                beacon(frame, scale, seconds);
                reflection(frame, seconds);
            }),
            state
                .foreground
                .draw(renderer, size, |frame| rasterize(frame, forest)),
        ]
    }
}

fn sunset(frame: &mut Frame) {
    let (w, h) = (frame.width(), frame.height());
    let point = |x: f32, y: f32| Point::new(x * w, y * h);
    let scale = w.min(h * 0.95);
    let sky = gradient::Linear::new(Point::ORIGIN, point(0., HORIZON))
        .add_stop(0., color!(0x171831))
        .add_stop(0.32, color!(0x463c73))
        .add_stop(0.58, color!(0xb26085))
        .add_stop(0.82, color!(0xff9579))
        .add_stop(1., color!(0xffd69b));
    if h < 140. {
        let radius = 10.;
        let banner = Path::new(|p| {
            p.move_to(Point::new(0., h));
            p.line_to(Point::new(0., radius));
            p.quadratic_curve_to(Point::ORIGIN, Point::new(radius, 0.));
            p.line_to(Point::new(w - radius, 0.));
            p.quadratic_curve_to(Point::new(w, 0.), Point::new(w, radius));
            p.line_to(Point::new(w, h));
            p.close();
        });
        frame.fill(&banner, sky);
    } else {
        frame.fill_rectangle(Point::ORIGIN, Size::new(w, h), sky);
    }
    let sun = point(SUN_X, 0.54);
    let radius = scale * 0.176;
    for i in 1..=3 {
        let ring = Path::circle(sun, radius * (1. + i as f32 * 0.38));
        frame.fill(&ring, color!(0xffbc88).scale_alpha(0.052));
        frame.stroke(
            &ring,
            Stroke::default().with_color(color!(0xffdcc0).scale_alpha(0.20)),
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
    let water = gradient::Linear::new(point(0., HORIZON), point(0., 1.))
        .add_stop(0., color!(0xffaf8a))
        .add_stop(0.24, color!(0xab6585))
        .add_stop(1., color!(0x373256));
    frame.fill_rectangle(point(0., HORIZON), Size::new(w, h * (1. - HORIZON)), water);
    for (x, y) in [(0.32, 0.71), (0.22, 0.731), (0.73, 0.714)] {
        frame.fill(
            &Path::new(|p| {
                let edge = if x > 0.5 { 1. } else { 0. };
                p.move_to(point(edge, y - 0.05));
                for i in 1..=48 {
                    let t = i as f32 / 48.;
                    let bank = y - (1. - t) * (0.052 + variation(i) * 0.012);
                    p.line_to(point(edge + t * (x - edge), bank));
                }
                p.line_to(point(edge, y));
                p.close();
            }),
            color!(0x53385e),
        );
    }
    let (foot, top) = tower(frame.size(), scale);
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
            let next_dx = dx + scale * 0.024 / 8.;
            let next_y = pos + (foot.y - top.y) / 8.;
            p.line_to(Point::new(foot.x - next_dx, next_y));
            p.move_to(Point::new(foot.x - dx, pos));
            p.line_to(Point::new(foot.x + next_dx, next_y));
        }
    });
    frame.stroke(&mast, Stroke::default().with_color(HILLS).with_width(1.45));
}

fn tower(size: Size, scale: f32) -> (Point, Point) {
    let foot = Point::new(size.width * 0.764, size.height * 0.731);
    (foot, Point::new(foot.x, foot.y - scale * 0.405))
}

fn reflection(frame: &mut Frame, seconds: f32) {
    let (w, h) = (frame.width(), frame.height());
    for i in 0..115 {
        let y = variation(i) * 0.17;
        // Neighbouring glints share a travelling wave, with a smaller ripple on each crest.
        let swell = (y * 86. - seconds * 1.45).sin();
        let ripple = (variation(i + 480) * TAU + seconds * 2.1).sin();
        let length = w * (0.006 + variation(i + 120) * 0.085) * (1. + ripple * 0.18);
        let x = SUN_X + (variation(i + 240) - 0.5) * (0.12 + y) + swell * 0.009;
        let brightness = (0.84 - y * 4.) * (0.88 + ripple * 0.23);
        frame.fill_rectangle(
            Point::new(
                x * w - length / 2.,
                (HORIZON + y * (1. + 0.015 * swell)) * h,
            ),
            Size::new(length, 0.6 + variation(i + 360)),
            color!(0xffefb6).scale_alpha(brightness),
        );
    }
}

fn beacon(frame: &mut Frame, scale: f32, seconds: f32) {
    let (_, top) = tower(frame.size(), scale);
    let phase = seconds / 2.6;
    let pulse = (TAU * phase).cos();
    for offset in [0., 0.5] {
        let t = (phase * 0.5 + offset).fract();
        let radius = scale * (0.014 + 0.135 * t);
        let light = color!(0xffe7bc).scale_alpha(0.52 * (PI * t).sin() * (1. - t));
        frame.stroke(
            &Path::circle(top, radius),
            Stroke::default().with_color(light).with_width(1.25),
        );
    }
    for r in [0.014, 0.034, 0.062] {
        frame.fill(
            &Path::circle(top, scale * r * (1. + pulse * 0.07)),
            color!(0xffb48f).scale_alpha(0.24 + 0.055 * pulse),
        );
    }
    frame.fill(
        &Path::circle(top, scale * (0.007 + 0.0008 * pulse)),
        color!(0xfff7d7),
    );
}

fn forest(frame: &mut Frame) {
    ridge(
        frame,
        &[0.88, 0.85, 0.817, 0.80, 0.775, 0.714, 0.692, 0.66, 0.61],
        HILLS,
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

fn stars(frame: &mut Frame, scale: f32, seconds: f32) {
    let sun = Point::new(SUN_X * frame.width(), 0.54 * frame.height());
    // Deterministic positions keep the sky still as the window resizes.
    let small = frame.height() < 140.;
    for i in 1..if small { 64 } else { 155 } {
        let x = variation(i);
        let y = variation(i + 180) * 0.43;
        let star = Point::new(x * frame.width(), y * frame.height());
        if star.distance(sun) <= scale * 0.176 || (small && !(0.05..0.95).contains(&x)) {
            continue;
        }
        let phase = variation(i + 510) * TAU + seconds * (0.8 + variation(i + 690) * 1.35);
        let shimmer = phase.sin();
        let light = color!(0xffedde).scale_alpha((0.9 - y * 1.65) * (0.74 + 0.36 * shimmer));
        if i % 26 == 0 {
            let flare = (1. + 0.24 * shimmer) * if small { 0.55 } else { 1. };
            frame.fill(&Path::circle(star, 4. * flare), light.scale_alpha(0.16));
            frame.fill(
                &Path::new(|p| {
                    p.move_to(Point::new(star.x, star.y - 5. * flare));
                    for (dx, dy) in [
                        (0.8, -0.8),
                        (3.5, 0.),
                        (0.8, 0.8),
                        (0., 5.),
                        (-0.8, 0.8),
                        (-3.5, 0.),
                        (-0.8, -0.8),
                    ] {
                        p.line_to(Point::new(star.x + dx * flare, star.y + dy * flare));
                    }
                    p.close();
                }),
                light,
            );
        } else {
            let radius = (0.5 + variation(i + 350) * 0.65) * if small { 0.7 } else { 1. };
            frame.fill(&Path::circle(star, radius), light);
        }
    }
}

fn meteors(frame: &mut Frame, scale: f32, seconds: Option<f32>) {
    for (x, y, length, offset) in [(0.26, 0.164, 0.19, 0.6), (0.67, 0.27, 0.085, 8.6)] {
        let t = seconds.map_or(0.5, |s| ((s + offset) % 16.) / 2.4);
        if t >= 1. {
            continue;
        }
        let drift = (0.5 - t) * scale * 0.24;
        let head = Point::new(x * frame.width() + drift, y * frame.height() - drift * 0.52);
        let tail = Point::new(head.x + scale * length, head.y - scale * length * 0.52);
        let light = color!(0xffdfbd).scale_alpha((PI * t).sin().powi(2));
        let trail = gradient::Linear::new(head, tail)
            .add_stop(0., light.scale_alpha(0.9))
            .add_stop(1., light.scale_alpha(0.));
        frame.fill(
            &Path::new(|p| {
                p.move_to(head);
                p.line_to(tail);
                p.line_to(Point::new(head.x, head.y + 1.6));
                p.close();
            }),
            trail,
        );
        frame.fill(&Path::circle(head, 1.3), light);
    }
}

fn variation(index: u32) -> f32 {
    // Mix the index instead of storing random state in the canvas.
    let bits = index.wrapping_mul(0x9e37_79b9);
    let bits = (bits ^ (bits >> 16)).wrapping_mul(0x85eb_ca6b);
    bits as f32 / u32::MAX as f32
}

fn ridge(frame: &mut Frame, heights: &[f32], ink: Color, trees: f32) {
    let (w, h) = (frame.width(), frame.height());
    let path = Path::new(|p| {
        p.move_to(Point::new(0., h));
        for i in 0..=160 {
            let x = i as f32 / 160.;
            let t = x * (heights.len() - 1) as f32;
            let j = (t as usize).min(heights.len() - 2);
            let noise = variation(i);
            let y =
                h * (heights[j] + (heights[j + 1] - heights[j]) * (t - j as f32) + noise * 0.007);
            p.line_to(Point::new(x * w, y));
            if trees > 0. {
                let edge = (x * 2. - 1.).abs();
                let size = trees * w.min(h) * (0.15 + edge * edge) * (0.22 + variation(i + 160));
                pine(p, Point::new(x * w, y), size, i);
                p.line_to(Point::new(x * w, y));
            }
        }
        p.line_to(Point::new(w, h));
        p.close();
    });
    frame.fill(&path, ink);
}

fn pine(p: &mut canvas::path::Builder, base: Point, size: f32, i: u32) {
    // Wider gaps between tall crowns keep the foreground branches visible.
    let size = if size > 30. && !i.is_multiple_of(4) {
        size * 0.55
    } else {
        size
    };
    let tiers = if size > 18. { 7 } else { 3 };
    let tip = Point::new(base.x, base.y - size);
    let branch = |side: f32, tier: u32| {
        let t = tier as f32 / tiers as f32;
        let reach = size * side * (0.035 + t * 0.135) * (0.8 + variation(i * 7 + tier) * 0.4);
        let outer = Point::new(tip.x + reach, tip.y + t * size * 1.1);
        let inner = Point::new(tip.x + reach * 0.44, tip.y + (t * 1.1 - 0.055) * size);
        (outer, inner)
    };
    for tier in (1..=tiers).rev() {
        let (outer, inner) = branch(-1., tier);
        p.line_to(inner);
        p.line_to(outer);
    }
    p.line_to(tip);
    for tier in 1..=tiers {
        let (outer, inner) = branch(1., tier);
        p.line_to(outer);
        p.line_to(inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        widget::canvas::Program,
        window::{Event, RedrawRequest},
    };

    fn send(scene: &mut Scene, animate: bool, event: Event) -> RedrawRequest {
        Landscape { animate }
            .update(
                scene,
                &canvas::Event::Window(event),
                Rectangle::with_size(Size::new(534., 780.)),
                mouse::Cursor::Unavailable,
            )
            .map_or(RedrawRequest::Wait, |action| action.into_inner().1)
    }

    #[test]
    fn unrelated_redraws_do_not_speed_up_or_delay_the_landscape() {
        let mut scene = Scene::default();
        let start = Instant::now();
        let next = start + FRAME_INTERVAL;
        for now in [start, start + FRAME_INTERVAL / 2] {
            assert_eq!(
                send(&mut scene, true, Event::RedrawRequested(now)),
                RedrawRequest::At(next)
            );
            assert!(scene.elapsed.is_zero());
        }
        assert_eq!(
            send(&mut scene, true, Event::RedrawRequested(next)),
            RedrawRequest::At(next + FRAME_INTERVAL)
        );
        assert_eq!(scene.elapsed, FRAME_INTERVAL);
    }

    #[test]
    fn unfocused_scene_sleeps_and_resumes_without_skipping_ahead() {
        let mut scene = Scene::default();
        let start = Instant::now();
        send(&mut scene, true, Event::RedrawRequested(start));
        send(&mut scene, true, Event::Unfocused);
        let later = start + Duration::from_secs(30);
        assert_eq!(
            send(&mut scene, true, Event::RedrawRequested(later)),
            RedrawRequest::Wait
        );
        assert_eq!(
            send(&mut scene, true, Event::Focused),
            RedrawRequest::NextFrame
        );
        send(&mut scene, true, Event::RedrawRequested(later));
        assert!(scene.elapsed.is_zero());
    }

    #[test]
    fn static_scene_never_schedules_frames() {
        let mut scene = Scene::default();
        for event in [Event::Focused, Event::RedrawRequested(Instant::now())] {
            assert_eq!(send(&mut scene, false, event), RedrawRequest::Wait);
        }
    }
}
