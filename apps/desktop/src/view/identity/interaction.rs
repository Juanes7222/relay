use super::{Crop, Event, Message, Target, View, colors, feedback, transition};
use iced::{
    Fill, Point, Rectangle, Renderer, Size, Theme, mouse,
    widget::canvas::{
        self, Action, Canvas, Frame, Geometry, LineCap, LineDash, LineJoin, Path, Stroke,
    },
    window,
};

pub(super) fn upload(animate: bool, hovering: bool, enabled: bool) -> View<'static> {
    Canvas::new(Upload {
        animate,
        hovering,
        enabled,
    })
    .width(Fill)
    .height(Fill)
    .into()
}

struct Upload {
    animate: bool,
    hovering: bool,
    enabled: bool,
}

impl canvas::Program<Message> for Upload {
    type State = feedback::State;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        if let canvas::Event::Window(window::Event::RedrawRequested(now)) = event {
            let active = self.enabled && (self.hovering || cursor.is_over(bounds));
            if state.advance(active, self.animate, *now) {
                return Some(Action::request_redraw_at(*now + transition::FRAME));
            }
        }
        None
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
        let c = colors(theme);
        let t = state.progress;
        let outline = Path::rounded_rectangle(
            Point::new(1., 1.),
            Size::new((bounds.width - 2.).max(0.), bounds.height - 2.),
            12.into(),
        );
        frame.fill(&outline, c.accent.scale_alpha(0.035 + t * 0.08));
        frame.stroke(
            &outline,
            Stroke {
                line_dash: LineDash {
                    segments: &[5., 4.],
                    offset: 0,
                },
                ..Stroke::default()
                    .with_width(1.3)
                    .with_color(c.accent.scale_alpha(0.48 + t * 0.52))
            },
        );
        let x = 38.;
        let y = bounds.height / 2.;
        frame.fill(&Path::circle(Point::new(x, y), 21. + t * 2.), c.selected);
        let stroke = Stroke::default()
            .with_color(c.accent)
            .with_width(1.9)
            .with_line_cap(LineCap::Round)
            .with_line_join(LineJoin::Round);
        let tray = Path::new(|path| {
            path.move_to(Point::new(x - 9., y + 3.));
            path.line_to(Point::new(x - 9., y + 8.));
            path.line_to(Point::new(x + 9., y + 8.));
            path.line_to(Point::new(x + 9., y + 3.));
        });
        frame.stroke(&tray, stroke);
        let top = y - 9. - 4. * t;
        let arrow = Path::new(|path| {
            path.move_to(Point::new(x - 5., top + 5.));
            path.line_to(Point::new(x, top));
            path.line_to(Point::new(x + 5., top + 5.));
            path.move_to(Point::new(x, top));
            path.line_to(Point::new(x, top + 12.));
        });
        frame.stroke(&arrow, stroke);
        vec![frame.into_geometry()]
    }
}

pub(super) fn handle(target: Target, crop: Crop, image: (u32, u32)) -> View<'static> {
    Canvas::new(Pan {
        target,
        crop,
        image,
    })
    .width(Fill)
    .height(Fill)
    .into()
}

struct Pan {
    target: Target,
    crop: Crop,
    image: (u32, u32),
}

impl canvas::Program<Message> for Pan {
    type State = Option<(Point, Crop)>;

    fn update(
        &self,
        anchor: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                *anchor = Some((cursor.position_over(bounds)?, self.crop));
                Some(Action::request_redraw().and_capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let (start, crop) = (*anchor)?;
                // Scrollable translates the cursor, while the raw event remains in window coordinates.
                let change = cursor.position()? - start;
                let next = crop.dragged(
                    self.image,
                    change.x / bounds.width,
                    change.y / bounds.height,
                );
                if next == self.crop {
                    return Some(Action::capture());
                }
                Some(
                    Action::publish(Message::Identity(self.target, Event::Adjust(next)))
                        .and_capture(),
                )
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if anchor.take().is_some() =>
            {
                Some(Action::request_redraw().and_capture())
            }
            canvas::Event::Window(window::Event::Unfocused)
            | canvas::Event::Mouse(mouse::Event::CursorLeft) => {
                *anchor = None;
                None
            }
            _ => None,
        }
    }

    fn mouse_interaction(
        &self,
        anchor: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if anchor.is_some() {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(bounds) {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        _: &Self::State,
        _: &Renderer,
        _: &Theme,
        _: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        Vec::new()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        time::{Duration, Instant},
        widget::canvas::Program,
    };

    #[test]
    fn upload_motion_stops_at_rest_and_skips_frames_with_reduced_motion() {
        let mut state = feedback::State::default();
        let now = Instant::now();
        let bounds = Rectangle::with_size(Size::new(360., 88.));
        let mut frame = |animate, hovering, cursor, ms| {
            let update = Upload {
                animate,
                hovering,
                enabled: true,
            }
            .update(
                &mut state,
                &canvas::Event::Window(window::Event::RedrawRequested(
                    now + Duration::from_millis(ms),
                )),
                bounds,
                cursor,
            );
            (update.is_some(), state.progress)
        };
        let inside = mouse::Cursor::Available(bounds.center());
        let outside = mouse::Cursor::Unavailable;
        assert_eq!(frame(true, false, outside, 0), (false, 0.));
        assert!(frame(true, false, inside, 10).0);
        let (moving, value) = frame(true, false, inside, 70);
        assert!(moving && value > 0. && value < 1.);
        assert_eq!(frame(true, true, outside, 240), (false, 1.));
        assert!(frame(true, false, outside, 250).0);
        assert_eq!(frame(false, false, outside, 260), (false, 0.));
        assert_eq!(frame(false, true, outside, 270), (false, 1.));
    }

    #[test]
    fn panning_uses_scroll_adjusted_coordinates_and_stops_on_release() {
        let pan = Pan {
            target: Target::Profile,
            crop: Crop {
                zoom: 200,
                ..Crop::default()
            },
            image: (200, 200),
        };
        let bounds = Rectangle::new(Point::new(50., 140.), Size::new(100., 100.));
        let mut anchor = None;
        let mut mouse_event = |event, point| {
            pan.update(
                &mut anchor,
                &canvas::Event::Mouse(event),
                bounds,
                mouse::Cursor::Available(point),
            )
        };
        let left = mouse::Button::Left;
        assert!(mouse_event(mouse::Event::ButtonPressed(left), bounds.center()).is_some());
        let moved = mouse::Event::CursorMoved {
            position: Point::new(120., 80.),
        };
        let point = Point::new(120., 180.);
        let (message, _, _) = mouse_event(moved, point).unwrap().into_inner();
        assert!(matches!(
            message,
            Some(Message::Identity(
                Target::Profile,
                Event::Adjust(Crop {
                    x: 30,
                    y: 60,
                    zoom: 200,
                    ..
                })
            ))
        ));
        assert!(mouse_event(mouse::Event::ButtonReleased(left), point).is_some());
        assert!(mouse_event(moved, point).is_none());
    }
}
