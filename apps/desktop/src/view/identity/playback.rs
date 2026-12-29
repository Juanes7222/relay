use super::{App, Message, Upload, Uuid, View};
use iced::{
    ContentFit, Event, Length, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, renderer,
        widget::{Tree, tree},
    },
    mouse,
    widget::image::{self, Handle},
    window,
};
use relay_protocol::control::FRAME_MS;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(super) enum Shape {
    Portrait(f32),
    Icon(f32),
    Banner,
}

pub(super) fn visual(
    app: &App,
    key: Option<Uuid>,
    draft: Option<&Upload>,
    shape: Shape,
    direct: bool,
) -> Option<View<'static>> {
    if draft.is_some_and(|slot| slot.removed) {
        return None;
    }
    let local = draft.and_then(|slot| slot.image.as_ref());
    let poster = local
        .map(|image| &image.preview)
        .or_else(|| app.pictures.images.get(&key?))?
        .clone();
    let enabled = app.motion_enabled() && !app.pictures.paused;
    let remote =
        key.filter(|key| enabled && local.is_none() && app.pictures.animated.contains(key));
    let frames = if enabled {
        draft
            .and_then(|slot| slot.motion.as_ref())
            .map(|motion| motion.frames.clone())
            .or_else(|| {
                app.pictures
                    .loops
                    .iter()
                    .find(|(id, _)| Some(*id) == remote)
                    .map(|(_, frames)| frames.clone())
            })
    } else {
        None
    };
    let request = remote.filter(|id| frames.is_none() && app.pictures.can_request(*id));
    Some(View::new(Media {
        poster,
        frames,
        shape,
        request,
        direct,
    }))
}

struct Media {
    poster: Handle,
    frames: Option<Arc<[Handle]>>,
    shape: Shape,
    request: Option<Uuid>,
    direct: bool,
}

#[derive(Default)]
struct Playback {
    start: Option<Instant>,
    index: Option<usize>,
    requested: Option<Uuid>,
}

const HOVER: Duration = Duration::from_millis(120);
const FRAME: Duration = Duration::from_millis(FRAME_MS as u64);

impl Playback {
    fn advance(
        &mut self,
        now: Instant,
        visible: bool,
        hovered: bool,
        media: &Media,
    ) -> (Option<Instant>, Option<Uuid>) {
        self.index = None;
        if !visible
            || !(media.direct || hovered)
            || (media.frames.is_none() && media.request.is_none())
        {
            self.start = None;
            self.requested = None;
            return (None, None);
        }
        let start = *self.start.get_or_insert(now);
        if let Some(frames) = media.frames.as_deref().filter(|f| !f.is_empty()) {
            let elapsed = now.saturating_duration_since(start);
            let step = elapsed.as_millis() / FRAME.as_millis();
            self.index = Some((step % frames.len() as u128) as usize);
            return (
                Some(
                    now + FRAME
                        - Duration::from_millis((elapsed.as_millis() % FRAME.as_millis()) as u64),
                ),
                None,
            );
        }
        if !media.direct && now < start + HOVER {
            return (Some(start + HOVER), None);
        }
        if self.requested != media.request {
            self.requested = media.request;
            (None, media.request)
        } else {
            (None, None)
        }
    }
}

impl Widget<Message, Theme, Renderer> for Media {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Playback>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Playback::default())
    }
    fn size(&self) -> Size<Length> {
        match self.shape {
            Shape::Banner => Size::new(Length::Fill, Length::Fill),
            Shape::Portrait(s) | Shape::Icon(s) => Size::new(s.into(), s.into()),
        }
    }
    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let size = self.size();
        layout::Node::new(limits.resolve(size.width, size.height, Size::ZERO))
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<Playback>();
        let bounds = layout.bounds();
        let hovered = cursor.is_over(bounds) && cursor.is_over(*viewport);
        match event {
            Event::Window(window::Event::RedrawRequested(now)) => {
                let (next, request) =
                    state.advance(*now, viewport.intersects(&bounds), hovered, self);
                if let Some(at) = next {
                    shell.request_redraw_at(at);
                }
                if let Some(id) = request {
                    shell.publish(Message::LoadMotion(
                        id,
                        matches!(self.shape, Shape::Portrait(_)),
                        matches!(self.shape, Shape::Banner),
                    ));
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft)
                if !self.direct
                    && (self.frames.is_some() || self.request.is_some())
                    && state.start.is_some() != hovered =>
            {
                shell.request_redraw()
            }
            _ => {}
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if !viewport.intersects(&layout.bounds()) {
            return;
        }
        let state = tree.state.downcast_ref::<Playback>();
        let frame = state
            .index
            .and_then(|index| self.frames.as_ref()?.get(index))
            .unwrap_or(&self.poster);
        image::draw(
            renderer,
            layout,
            frame,
            None,
            Default::default(),
            ContentFit::Cover,
            image::FilterMethod::Linear,
            Default::default(),
            1.,
            1.,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_portraits_play_independently_and_offscreen_images_sleep() {
        let now = Instant::now();
        let id = Uuid::new_v4();
        let poster = Handle::from_rgba(1, 1, vec![0; 4]);
        let mut media = Media {
            poster: poster.clone(),
            frames: None,
            shape: Shape::Portrait(34.),
            request: Some(id),
            direct: false,
        };
        let mut hovered = Playback::default();
        let mut other = Playback::default();
        assert_eq!(
            hovered.advance(now, true, true, &media),
            (Some(now + HOVER), None)
        );
        assert_eq!(
            hovered.advance(now + HOVER, true, true, &media),
            (None, Some(id))
        );
        assert_eq!(
            hovered.advance(now + HOVER, true, true, &media),
            (None, None)
        );
        media.frames = Some(vec![poster; 3].into());
        assert!(hovered.advance(now + HOVER, true, true, &media).0.is_some());
        assert_eq!(hovered.index, Some(1));
        assert_eq!(other.advance(now, true, false, &media), (None, None));
        assert_eq!(other.index, None);
        assert_eq!(
            hovered.advance(now + HOVER, true, false, &media),
            (None, None)
        );
        assert_eq!(hovered.index, None);
        media.direct = true;
        assert!(other.advance(now, true, false, &media).0.is_some());
        assert_eq!(other.advance(now, false, false, &media), (None, None));
    }
}
