use super::{
    App, Message, Tone, View, colors, paint,
    transition::{Destination, Drawer, FRAME, Reveal, arrival_remaining},
};
use iced::{
    Border, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay,
        renderer::{self, Renderer as _},
        widget::{Operation, Tree, tree},
    },
    animation::{Animation, Easing},
    time::{Duration, Instant},
    widget::button,
    window,
};

#[derive(Clone, Copy)]
pub(super) enum Effect {
    Navigation,
    Control,
    Icon,
    Row,
    Card,
    Speaking(bool),
    PlayerControls,
    Participant {
        id: uuid::Uuid,
        joined: Option<Instant>,
    },
    Notice(Instant),
    Departure(Instant),
    Bubble(iced::border::Radius),
    Arrival {
        start: Instant,
        own: bool,
    },
    Reveal {
        destination: Destination,
        waiting: bool,
    },
    Drawer {
        open: bool,
        moving: bool,
    },
}

pub(super) fn control<'a>(
    app: &App,
    button: button::Button<'a, Message>,
    tone: Tone,
    effect: Effect,
) -> View<'a> {
    let button = button.style(move |theme, status| {
        let mut style = paint(tone)(theme, status);
        if status == button::Status::Hovered {
            style.background = paint(tone)(theme, button::Status::Active).background;
        }
        if matches!(effect, Effect::Icon) {
            let c = colors(theme);
            let ink = match tone {
                Tone::Selected => c.accent,
                Tone::Danger => c.danger,
                Tone::Live => c.live,
                _ => c.muted,
            };
            style.border = Border::default()
                .rounded(12)
                .width(1)
                .color(ink.scale_alpha(0.15));
            if matches!(tone, Tone::Quiet) && status != button::Status::Pressed {
                style.background = Some(c.raised.into());
            }
        }
        style
    });
    wrap(button.into(), app.motion_enabled(), effect, tone)
}

pub(super) fn highlight<'a>(content: View<'a>, animate: bool, effect: Effect) -> View<'a> {
    wrap(content, animate, effect, Tone::Quiet)
}

fn wrap<'a>(content: View<'a>, animate: bool, effect: Effect, tone: Tone) -> View<'a> {
    View::new(Feedback {
        content,
        animate,
        effect,
        tone,
    })
}

struct Feedback<'a> {
    content: View<'a>,
    animate: bool,
    effect: Effect,
    tone: Tone,
}

#[derive(Default)]
struct Arrival {
    remaining: f32,
    participant: Option<uuid::Uuid>,
}

#[derive(Default)]
pub(super) struct State {
    hover: Option<Animation<bool>>,
    pub(super) progress: f32,
}

impl State {
    fn advance_controls(&mut self, inside: bool, animate: bool, now: Instant) -> bool {
        if animate && inside && self.hover.is_none() {
            self.hover = Some(
                Animation::new(self.progress > 0.)
                    .duration(Duration::from_millis(180))
                    .easing(Easing::Custom(super::transition::smoothstep)),
            );
        }
        self.advance(inside, animate, now)
    }

    pub(super) fn advance(&mut self, inside: bool, animate: bool, now: Instant) -> bool {
        if !animate || (!inside && self.hover.is_none()) {
            self.hover = None;
            self.progress = f32::from(inside);
            return false;
        }
        let hover = self.hover.get_or_insert_with(|| {
            Animation::new(self.progress > 0.)
                .duration(Duration::from_millis(155))
                .easing(Easing::EaseOutCubic)
        });
        if hover.value() != inside {
            hover.go_mut(inside, now);
        }
        self.progress = hover.interpolate(0., 1., now);
        if hover.is_animating(now) {
            return true;
        }
        if !inside {
            self.hover = None;
        }
        false
    }
}

impl Feedback<'_> {
    fn controls_hidden(&self, tree: &Tree) -> bool {
        matches!(self.effect, Effect::PlayerControls)
            && tree.state.downcast_ref::<State>().progress < 0.85
    }

    fn content_layout<'a>(&self, layout: Layout<'a>) -> Layout<'a> {
        if matches!(self.effect, Effect::Drawer { .. }) {
            layout.child(0)
        } else {
            layout
        }
    }
}

impl Widget<Message, Theme, Renderer> for Feedback<'_> {
    fn tag(&self) -> tree::Tag {
        match self.effect {
            Effect::Arrival { .. }
            | Effect::Participant { .. }
            | Effect::Notice(_)
            | Effect::Departure(_) => tree::Tag::of::<Arrival>(),
            Effect::Reveal { .. } => tree::Tag::of::<Reveal>(),
            Effect::Drawer { .. } => tree::Tag::of::<Drawer>(),
            _ => tree::Tag::of::<State>(),
        }
    }

    fn state(&self) -> tree::State {
        match self.effect {
            Effect::Arrival { .. } | Effect::Notice(_) | Effect::Departure(_) => {
                tree::State::new(Arrival::default())
            }
            Effect::Participant { id, .. } => tree::State::new(Arrival {
                participant: Some(id),
                remaining: 0.,
            }),
            Effect::Reveal { .. } => tree::State::new(Reveal::default()),
            Effect::Drawer { open, moving } => {
                tree::State::new(Drawer::new(if moving { !open } else { open }))
            }
            _ => tree::State::new(State::default()),
        }
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        // Never transfer a speaker halo or an in-progress slider drag to the next occupant.
        if let Effect::Participant { id, .. } = self.effect
            && tree.state.downcast_ref::<Arrival>().participant != Some(id)
        {
            tree.state = self.state();
            tree.children = self.children();
            return;
        }
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        if let Effect::Drawer { open, moving } = self.effect {
            let drawer = tree.state.downcast_mut::<Drawer>();
            if !moving || !self.animate {
                *drawer = Drawer::new(open);
            }
            // Give the chat only the visible width. Member names keep their full layout
            // and the rest of the drawer extends beyond the window's right edge.
            let mut size = node.size();
            size.width = (size.width * drawer.fraction).round();
            layout::Node::with_children(size, vec![node])
        } else {
            node
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let layout = self.content_layout(layout);
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        // Canvas updates otherwise keep requesting frames for speakers scrolled out of view.
        if matches!(self.effect, Effect::Speaking(_))
            && matches!(event, Event::Window(window::Event::RedrawRequested(_)))
            && !viewport.intersects(&bounds)
        {
            return;
        }
        if matches!(self.effect, Effect::PlayerControls) {
            // The bar follows the whole player window, including its resize edges.
            let inside = cursor.position().is_some();
            let state = tree.state.downcast_mut::<State>();
            if let Event::Window(window::Event::RedrawRequested(now)) = event {
                if state.advance_controls(inside, self.animate, *now) {
                    shell.request_redraw_at(*now + FRAME);
                }
            } else if inside
                != state
                    .hover
                    .as_ref()
                    .map_or(state.progress > 0., Animation::value)
            {
                shell.request_redraw();
            }
            if self.controls_hidden(tree) {
                return;
            }
        }
        let layout = self.content_layout(layout);
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        match self.effect {
            Effect::PlayerControls => return,
            Effect::Arrival { .. }
            | Effect::Participant { .. }
            | Effect::Notice(_)
            | Effect::Departure(_) => {
                if let Event::Window(window::Event::RedrawRequested(now)) = event {
                    let (remaining, next) = match self.effect {
                        Effect::Departure(start) => {
                            let fade = super::transition::room_fade(start, *now, true);
                            if fade.1.is_none() {
                                shell.invalidate_widgets();
                            }
                            fade
                        }
                        Effect::Notice(start) => {
                            super::transition::notice_frame(start, *now, self.animate)
                        }
                        Effect::Participant {
                            joined: Some(start),
                            ..
                        } if self.animate => super::transition::room_fade(start, *now, false),
                        Effect::Arrival { start, .. } if self.animate => {
                            let remaining = arrival_remaining(start, *now);
                            (remaining, (remaining > 0.).then_some(*now + FRAME))
                        }
                        _ => (0., None),
                    };
                    tree.state.downcast_mut::<Arrival>().remaining = remaining;
                    if let Some(next) = next
                        && viewport.intersects(&bounds)
                    {
                        shell.request_redraw_at(next);
                    }
                }
                return;
            }
            Effect::Reveal {
                destination,
                waiting,
            } => {
                if let Event::Window(window::Event::RedrawRequested(now)) = event
                    && tree.state.downcast_mut::<Reveal>().update(
                        destination,
                        waiting,
                        self.animate && viewport.intersects(&bounds),
                        *now,
                    )
                {
                    shell.request_redraw_at(*now + FRAME);
                }
                return;
            }
            Effect::Drawer { open, moving } => {
                if moving && let Event::Window(window::Event::RedrawRequested(now)) = event {
                    let drawer = tree.state.downcast_mut::<Drawer>();
                    if drawer.update(open, *now) {
                        shell.request_redraw_at(*now + FRAME);
                    } else {
                        shell.publish(Message::PeopleSettled(open));
                    }
                    if bounds.width != (layout.bounds().width * drawer.fraction).round() {
                        shell.invalidate_layout();
                    }
                }
                return;
            }
            _ => {}
        }
        let state = tree.state.downcast_mut::<State>();
        if let Effect::Speaking(active) = self.effect {
            if let Event::Window(window::Event::RedrawRequested(now)) = event {
                if active && self.animate && state.hover.is_none() {
                    state.hover = Some(super::transition::speech_motion(state.progress > 0.));
                }
                if state.advance(active, self.animate, *now) {
                    shell.request_redraw_at(*now + FRAME);
                }
            }
            return;
        }
        let inside = cursor.is_over(layout.bounds()) && cursor.is_over(*viewport);
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            let visible = viewport.intersects(&layout.bounds());
            if state.advance(inside, self.animate && visible, *now) {
                shell.request_redraw_at(*now + FRAME);
            }
        } else if inside
            != state
                .hover
                .as_ref()
                .map_or(state.progress > 0., Animation::value)
        {
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if self.controls_hidden(tree) {
            return mouse::Interaction::None;
        }
        let layout = self.content_layout(layout);
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, Message, Theme, Renderer>> {
        if self.controls_hidden(tree) {
            return None;
        }
        let layout = self.content_layout(layout);
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let draw = |renderer: &mut Renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                self.content_layout(layout),
                cursor,
                viewport,
            );
        };
        if matches!(self.effect, Effect::PlayerControls) {
            let progress = tree.state.downcast_ref::<State>().progress;
            if progress >= 1. {
                draw(renderer);
            } else if progress > 0. {
                let bounds = layout.bounds();
                let offset = Vector::new(0., -(bounds.height * (1. - progress)).round());
                // Limit both the slide and the fade to the toolbar, leaving the video untouched.
                renderer.with_layer(bounds, |renderer| renderer.with_translation(offset, draw));
                renderer.with_layer(bounds, |renderer| {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: bounds + offset,
                            border: Border::default().rounded(12),
                            ..Default::default()
                        },
                        colors(theme).raised.scale_alpha(1. - progress),
                    );
                });
            }
            return;
        }
        if matches!(self.effect, Effect::Drawer { .. }) {
            draw(renderer);
            return;
        }
        let reveal = match self.effect {
            Effect::Notice(_) | Effect::Departure(_) | Effect::Participant { .. } => {
                let remaining = tree.state.downcast_ref::<Arrival>().remaining;
                if remaining >= 1. {
                    return;
                }
                // Keep small type and rounded edges on their final pixels during the fade.
                Some((remaining, Vector::ZERO))
            }
            Effect::Arrival { own, .. } => {
                let remaining = tree.state.downcast_ref::<Arrival>().remaining;
                let travel = if own {
                    Vector::new(4., 7.)
                } else {
                    Vector::new(-5., 4.)
                };
                Some((remaining, travel))
            }
            Effect::Reveal { destination, .. } => {
                let remaining = tree.state.downcast_ref::<Reveal>().remaining;
                let travel = match destination {
                    Destination::Video(_) => 0.,
                    Destination::Channel(_) => 4.,
                    Destination::Page(_) => 7.,
                };
                Some((remaining, Vector::new(0., travel)))
            }
            _ => None,
        };
        if let Some((remaining, travel)) = reveal {
            if remaining == 0. {
                draw(renderer);
            } else {
                let offset = Vector::new(
                    (travel.x * remaining).round(),
                    (travel.y * remaining).round(),
                );
                let clip = if !matches!(self.effect, Effect::Reveal { .. }) {
                    layout.bounds() + offset
                } else {
                    layout.bounds()
                };
                let Some(bounds) = clip.intersection(viewport) else {
                    return;
                };
                renderer.with_layer(bounds, |renderer| {
                    renderer.with_translation(offset, draw);
                });
                // Tiny Skia paints nested scroll layers after their parent. The wash
                // needs its own subsequent layer to fade text and avatars together.
                renderer.with_layer(bounds, |renderer| {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds,
                            ..Default::default()
                        },
                        colors(theme).base.scale_alpha(
                            if matches!(self.effect, Effect::Arrival { .. }) {
                                0.68 * remaining
                            } else {
                                remaining
                            },
                        ),
                    );
                });
            }
            return;
        }
        let p = tree.state.downcast_ref::<State>().progress;
        let c = colors(theme);
        let bounds = layout.bounds();
        if let Effect::Speaking(_) = self.effect {
            draw(renderer);
            if p > 0. {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds,
                        border: Border::default()
                            .rounded(16)
                            .width(1.5)
                            .color(c.live.scale_alpha(0.78 * p)),
                        ..Default::default()
                    },
                    c.live.scale_alpha(0.045 * p),
                );
            }
            return;
        }
        let tint = match self.tone {
            Tone::Live => c.live,
            Tone::Danger => c.danger,
            Tone::Selected => c.accent,
            Tone::Primary => iced::Color::WHITE,
            _ => c.muted,
        };
        // Keep hit targets stationary, including when a button is pressed near its edge.
        let offset = if self.animate {
            match self.effect {
                Effect::Navigation => Vector::new(3. * p, 0.),
                Effect::Control => Vector::new(0., -2. * p),
                _ => Vector::ZERO,
            }
        } else {
            Vector::ZERO
        };
        if p > 0. && matches!(self.effect, Effect::Row | Effect::Navigation) {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    border: Border::default().rounded(9),
                    ..Default::default()
                },
                tint.scale_alpha(0.12 * p),
            );
        }
        renderer.with_translation(offset, draw);
        if p > 0.
            && let Effect::Bubble(radius) = self.effect
        {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    border: Border::default()
                        .rounded(radius)
                        .width(1.)
                        .color(c.accent.scale_alpha(0.24 * p)),
                    ..Default::default()
                },
                c.accent.scale_alpha(0.045 * p),
            );
        }
        if p > 0. && matches!(self.effect, Effect::Control | Effect::Icon | Effect::Card) {
            let card = matches!(self.effect, Effect::Card);
            let border = Border::default()
                .rounded(match self.effect {
                    Effect::Card => 15,
                    Effect::Icon => 12,
                    _ => 9,
                })
                .width(1.)
                .color(c.accent.scale_alpha(if card { 0.55 * p } else { 0.18 * p }));
            renderer.fill_quad(
                renderer::Quad {
                    bounds: bounds + offset,
                    border,
                    ..Default::default()
                },
                tint.scale_alpha(if card { 0.035 * p } else { 0.13 * p }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_controls_reverse_smoothly_and_stop_at_rest() {
        let mut state = State::default();
        let now = Instant::now();
        assert!(!state.advance_controls(false, true, now));
        assert!(state.advance_controls(true, true, now));
        let mid = now + Duration::from_millis(90);
        assert!(state.advance_controls(true, true, mid));
        let opacity = state.progress;
        assert!((0.4..0.6).contains(&opacity));
        assert!(state.advance_controls(false, true, mid));
        assert!((state.progress - opacity).abs() < 0.01);
        assert!(!state.advance_controls(false, true, mid + Duration::from_millis(200)));
        assert_eq!(state.progress, 0.);
        assert!(!state.advance_controls(true, false, now));
        assert_eq!(state.progress, 1.);
        assert!(!state.advance_controls(false, false, now));
        assert_eq!(state.progress, 0.);
    }

    #[test]
    fn hover_can_reverse_and_stops_scheduling_frames_at_rest() {
        let mut state = State::default();
        let time = Instant::now();
        let mut step = |inside, ms| {
            let moving = state.advance(inside, true, time + Duration::from_millis(ms));
            (moving, state.progress)
        };
        assert_eq!(step(false, 0), (false, 0.));
        assert!(step(true, 10).0);
        let (moving, halfway) = step(true, 65);
        assert!(moving && halfway > 0. && halfway < 1.);
        let (moving, reversed) = step(false, 65);
        assert!(moving && (halfway - reversed).abs() < 0.001);
        assert_eq!(step(false, 240), (false, 0.));
        assert!(step(true, 260).0);
        assert_eq!(step(true, 470), (false, 1.));
        assert_eq!(step(true, 600), (false, 1.));
    }

    #[test]
    fn disabling_motion_finishes_the_transition_immediately() {
        let mut state = State::default();
        let now = Instant::now();
        assert!(state.advance(true, true, now));
        assert!(!state.advance(true, false, now));
        assert_eq!(state.progress, 1.);
        assert!(!state.advance(false, false, now));
        assert_eq!(state.progress, 0.);
    }
}
