use super::*;
use iced::{
    Color, Point, Rectangle, Renderer, Theme, color, mouse,
    widget::{
        canvas::{self, Frame, Geometry, Path},
        column, stack,
    },
};

pub(super) fn stage(
    label: &'static str,
    chord: &str,
    recording: bool,
    small: bool,
) -> View<'static> {
    let mut caps = row![]
        .spacing(if small { 5 } else { 11 })
        .align_y(Alignment::Center);
    if chord.is_empty() {
        caps = caps.push(cap(None, true, small));
    } else {
        let mut keys = chord.split('+').peekable();
        while let Some(key) = keys.next() {
            let last = keys.peek().is_none();
            caps = caps.push(cap(Some(key), last, small));
            if !last {
                caps = caps.push(icon(PLUS).size(if small { 13 } else { 18 }));
            }
        }
    }
    let heading = row![
        recording.then(|| container(Space::new())
            .width(8)
            .height(8)
            .style(|_| surface(color!(0xff8875), 4.))),
        text(label).size(14).font(MEDIUM),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let content = column![heading, caps]
        .spacing(if small { 10 } else { 16 })
        .align_x(Alignment::Center);
    button(stack![
        canvas::Canvas::new(Signal).width(Fill).height(Fill),
        container(content).center(Fill),
    ])
    .height(if small { 120 } else { 174 })
    .width(Fill)
    .padding(0)
    .style(|_, status| {
        let top = if status == button::Status::Hovered {
            color!(0x47396b)
        } else {
            color!(0x262442)
        };
        button::Style {
            background: Some(
                iced::gradient::Linear::new(iced::Radians(0.))
                    .add_stop(0., top)
                    .add_stop(1., color!(0x594075))
                    .into(),
            ),
            text_color: Color::WHITE,
            border: Border::default().rounded(16),
            ..Default::default()
        }
    })
    .on_press(Message::EditVoiceShortcut(Edit::Record))
    .into()
}

fn cap(key: Option<&str>, last: bool, small: bool) -> View<'static> {
    let pending = key == Some("…");
    let (face, rim) = if pending {
        (color!(0x75628f), color!(0x9280a9))
    } else if last {
        (color!(0xffca92), color!(0xe58b63))
    } else {
        (color!(0xfffaf5), color!(0xbab1cd))
    };
    let label: View = match key {
        Some(key) => text(keycap(key))
            .size(if small { 16 } else { 24 })
            .font(BOLD)
            .into(),
        None => icon(PLUS).size(24).into(),
    };
    let height = if small { 36. } else { 54. };
    let width = match key {
        Some("Ctrl" | "Shift" | "Alt") => height * 1.54,
        Some(name) if name.starts_with('F') => height * 1.28,
        _ => height * 1.08,
    };
    let radius = if small { 8. } else { 12. };
    container(
        container(label)
            .center_x(width)
            .center_y(height)
            .style(move |_| surface(face, radius - 1.)),
    )
    .padding(iced::Padding::new(2.).bottom(if small { 5. } else { 7. }))
    .style(move |_| container::Style {
        text_color: Some(if pending {
            Color::WHITE
        } else {
            color!(0x29223c)
        }),
        shadow: iced::Shadow {
            color: color!(0x191630).scale_alpha(0.5),
            offset: iced::Vector::new(0., 4.),
            blur_radius: 3.,
        },
        ..surface(rim, radius)
    })
    .into()
}

struct Signal;

impl canvas::Program<Message> for Signal {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let (w, h) = (bounds.width, bounds.height);
        let width = w * 0.32;
        for i in 0..(width / 7.) as u32 {
            let x = 12. + i as f32 * 7.;
            let t = x / width;
            let amplitude = (t * std::f32::consts::PI).sin().max(0.)
                * (0.16 + 0.12 * (t * 16.).sin() + 0.08 * (t * 41.).cos());
            let ink = if t < 0.45 {
                color!(0xb093ff)
            } else {
                color!(0xffac95)
            };
            for px in [x, w - x] {
                let len = (amplitude * h).max(3.);
                frame.fill_rectangle(
                    Point::new(px - 1.5, h * 0.58 - len / 2.),
                    iced::Size::new(3., len),
                    ink.scale_alpha((1. - t).max(0.) * 0.85),
                );
            }
        }
        for (x, y, radius) in [
            (0.08, 0.25, 1.5),
            (0.21, 0.82, 1.),
            (0.32, 0.18, 1.),
            (0.16, 0.34, 1.),
            (0.74, 0.24, 1.5),
            (0.84, 0.28, 1.),
            (0.9, 0.82, 1.5),
            (0.95, 0.38, 1.),
        ] {
            frame.fill(
                &Path::circle(Point::new(x * w, y * h), radius),
                color!(0xffd8b2),
            );
        }
        vec![frame.into_geometry()]
    }
}
