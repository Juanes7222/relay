use iced::{Point, Size, Subscription, Task, window};

use super::{App, Message, Pane};
use crate::video;

#[derive(Clone, Copy)]
pub enum Action {
    Opened,
    Drag,
    Resize(window::Direction),
    Moved(Point),
    Resized(Size),
    Next,
    Return,
    Close,
}

pub struct Windows {
    pub main: window::Id,
    pub floating: Option<window::Id>,
    position: Option<Point>,
    size: Size,
}

impl Default for Windows {
    fn default() -> Self {
        Self {
            main: window::Id::unique(),
            floating: None,
            position: None,
            size: Size::new(378., 217.),
        }
    }
}

impl Windows {
    pub fn events(&self) -> Subscription<Message> {
        use window::Event;
        window::events()
            .with(self.main)
            .filter_map(|(main, (id, event))| {
                if main == id {
                    match event {
                        Event::FileHovered(_) => Some(Message::HoverImage(true)),
                        Event::FilesHoveredLeft => Some(Message::HoverImage(false)),
                        Event::FileDropped(path) => Some(Message::DropImage(path)),
                        Event::CloseRequested => Some(Message::WindowClosed(id)),
                        Event::Resized(size) => Some(Message::WindowResized(size.width)),
                        _ => None,
                    }
                } else {
                    let action = match event {
                        Event::CloseRequested => Action::Close,
                        Event::Moved(point) => Action::Moved(point),
                        Event::Resized(size) => Action::Resized(size),
                        _ => return None,
                    };
                    Some(Message::Player(id, action))
                }
            })
    }

    pub fn sync(&mut self, show: bool) -> Option<Task<Message>> {
        match (show, self.floating) {
            (true, None) => {
                let position = self.position.map(window::Position::Specific).unwrap_or(
                    window::Position::SpecificWith(|size, monitor| {
                        Point::new(
                            (monitor.width - size.width - 32.).max(0.),
                            (monitor.height - size.height - 84.).max(0.),
                        )
                    }),
                );
                let (id, open) = window::open(window::Settings {
                    position,
                    size: self.size,
                    min_size: Some(Size::new(284., 180.)),
                    decorations: false,
                    minimizable: false,
                    level: window::Level::AlwaysOnTop,
                    exit_on_close_request: false,
                    #[cfg(windows)]
                    platform_specific: window::settings::PlatformSpecific {
                        drag_and_drop: false,
                        skip_taskbar: true,
                        undecorated_shadow: true,
                        corner_preference: window::settings::platform::CornerPreference::Round,
                    },
                    ..Default::default()
                });
                self.floating = Some(id);
                Some(open.map(|id| Message::Player(id, Action::Opened)))
            }
            (false, Some(id)) => {
                self.floating = None;
                Some(window::close(id))
            }
            _ => None,
        }
    }
}

impl App {
    pub(super) fn player_action(&mut self, id: window::Id, action: Action) -> Task<Message> {
        if self.windows.floating != Some(id) {
            // A fast return to the room can beat the native window creation.
            return if matches!(action, Action::Opened) && id != self.windows.main {
                window::close(id)
            } else {
                Task::none()
            };
        }
        let Some(call) = &mut self.call else {
            return Task::none();
        };
        match action {
            Action::Opened => {
                let focus = if !self.minimized && !self.hidden {
                    window::gain_focus(self.windows.main)
                } else {
                    Task::none()
                };
                #[cfg(windows)]
                let focus = Task::batch([
                    focus,
                    window::run(id, crate::overlay::enable_player_snap).discard(),
                ]);
                return focus;
            }
            Action::Drag => return window::drag(id),
            Action::Resize(direction) => return window::drag_resize(id, direction),
            Action::Moved(point) => self.windows.position = Some(point),
            Action::Resized(size) => {
                if size.width > 0. && size.height > 0. {
                    self.windows.size = size;
                }
            }
            Action::Next => call.video.next_floating(),
            Action::Close => {
                if let Some(stream) = call.video.request.floating {
                    call.video.act(video::Action::Watch(stream));
                }
            }
            Action::Return => {
                self.pane = Pane::Voice;
                self.minimized = false;
                self.menu.target = None;
                self.show_communities = false;
                self.confirmation = None;
                return window::minimize(self.windows.main, false)
                    .chain(window::gain_focus(self.windows.main));
            }
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        call,
        model::tests::voice_room,
        video::{Action as Video, Event},
    };
    use iced::widget::image::Handle;
    use relay_protocol::v1::{VideoCatalog, VideoPublication, VideoSourceKind};

    fn watching() -> App {
        let mut app = voice_room();
        let video = &mut app.call.as_mut().unwrap().video;
        video.event(Event::Available(true));
        video.event(Event::Catalog(VideoCatalog {
            publications: (1..=2)
                .map(|id| VideoPublication {
                    id,
                    user_id: format!("Presenter {id}"),
                    kind: VideoSourceKind::Screen as i32,
                    has_audio: true,
                    ..Default::default()
                })
                .collect(),
        }));
        for id in 1..=2 {
            drop(app.update(Message::Video(Video::Watch(id))));
        }
        drop(app.update(Message::Video(Video::MuteShared(2))));
        app
    }

    #[test]
    fn moving_to_chat_reuses_one_stream_and_returning_restores_the_grid() {
        let mut app = watching();
        let image = Handle::from_rgba(1, 1, vec![0, 0, 0, 255]);
        let call = app.call.as_mut().unwrap();
        call.video.event(Event::Frame(2, image.clone(), "test"));
        drop(app.update(Message::Channel(uuid::Uuid::new_v4())));
        let pip = app.windows.floating.unwrap();
        let video = &app.call.as_ref().unwrap().video;
        assert_eq!(video.request.subscriptions().collect::<Vec<_>>(), [2]);
        assert_eq!(video.frames[&2].id(), image.id());
        assert!(video.muted_audio.contains(&2));
        drop(app.update(Message::Player(pip, Action::Resized(Size::new(450., 300.)))));
        drop(app.update(Message::Player(pip, Action::Moved(Point::new(91., 110.)))));
        drop(app.update(Message::Channel(uuid::Uuid::new_v4())));
        assert_eq!(app.windows.floating, Some(pip));
        drop(app.update(Message::Pane(Pane::Appearance)));
        assert_eq!(app.windows.floating, Some(pip));
        assert_eq!(app.width, 1160.);
        drop(app.update(Message::Player(pip, Action::Next)));
        assert_eq!(app.call.as_ref().unwrap().video.request.floating, Some(1));
        drop(app.update(Message::Player(pip, Action::Return)));
        assert!(app.windows.floating.is_none());
        assert!(app.pane == Pane::Voice);
        let video = &app.call.as_ref().unwrap().video;
        assert_eq!(video.request.subscriptions().collect::<Vec<_>>(), [1, 2]);
        assert!(video.muted_audio.contains(&2));
        assert_eq!(app.windows.size, Size::new(450., 300.));
        assert_eq!(app.windows.position, Some(Point::new(91., 110.)));
    }

    #[test]
    fn closing_a_player_stops_the_selected_video_without_leaving_voice() {
        let mut app = watching();
        drop(app.update(Message::Video(Video::Expand(1))));
        drop(app.update(Message::Channel(uuid::Uuid::new_v4())));
        let pip = app.windows.floating.unwrap();
        assert_eq!(app.call.as_ref().unwrap().video.request.floating, Some(1));
        drop(app.update(Message::Player(pip, Action::Close)));
        let request = &app.call.as_ref().unwrap().video.request;
        assert!(app.windows.floating.is_none());
        assert!(request.subscriptions().next().is_none());
        assert_eq!(request.watching, [2]);
        drop(app.update(Message::Pane(Pane::Voice)));
        drop(app.update(Message::Channel(uuid::Uuid::new_v4())));
        drop(app.update(Message::Player(pip, Action::Close)));
        assert!(app.windows.floating.is_some());
        drop(app.update(Message::Call(
            app.call_id,
            call::Event::Video(Event::Catalog(VideoCatalog::default())),
        )));
        assert!(app.windows.floating.is_none());
    }

    #[test]
    fn minimizing_the_room_never_spawns_a_player_and_leaving_closes_it() {
        let mut app = watching();
        drop(app.update(Message::Minimized(true)));
        assert!(app.windows.floating.is_none());
        assert!(
            app.call
                .as_ref()
                .unwrap()
                .video
                .request
                .subscriptions()
                .next()
                .is_none()
        );
        drop(app.update(Message::Minimized(false)));
        drop(app.update(Message::Channel(uuid::Uuid::new_v4())));
        assert!(app.windows.floating.is_some());
        drop(app.update(Message::Leave));
        assert!(app.windows.floating.is_none());
        assert!(app.call.is_none());
    }

    #[test]
    fn compact_player_accepts_drag_and_resize_without_blocking_controls() {
        use iced::{
            Font, Rectangle, Renderer,
            advanced::{Layout, Shell, clipboard, layout::Limits, widget::Tree},
            mouse,
        };
        use window::Direction::*;
        let mut app = watching();
        drop(app.update(Message::Channel(uuid::Uuid::new_v4())));
        let pip = app.windows.floating.unwrap();
        let renderer = Renderer::new(Font::DEFAULT, 16.into());
        let size = Size::new(284., 180.);
        let click = |x, y, reveal| {
            let mut view = crate::view::window_view(&app, pip);
            let widget = view.as_widget_mut();
            let mut tree = Tree::new(&*widget);
            let node = widget.layout(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
            let mut messages = Vec::new();
            let mut send = |event: iced::Event, cursor| {
                widget.update(
                    &mut tree,
                    &event,
                    Layout::new(&node),
                    cursor,
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &Rectangle::with_size(size),
                );
            };
            if reveal {
                let now = iced::time::Instant::now();
                for time in [now, now + std::time::Duration::from_millis(210)] {
                    send(
                        iced::Event::Window(window::Event::RedrawRequested(time)),
                        mouse::Cursor::Available(Point::new(100., 100.)),
                    );
                }
            }
            for event in [
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                send(
                    iced::Event::Mouse(event),
                    mouse::Cursor::Available(Point::new(x, y)),
                );
            }
            assert_eq!(messages.len(), 1, "click at {x}, {y}");
            messages.remove(0)
        };
        assert!(matches!(
            click(261., 25., false),
            Message::Player(_, Action::Drag)
        ));
        let press = |x, y| click(x, y, true);
        assert!(matches!(press(80., 27.), Message::Player(_, Action::Drag)));
        assert!(matches!(
            press(140., 105.),
            Message::Player(_, Action::Drag)
        ));
        assert!(matches!(
            press(2., 90.),
            Message::Player(_, Action::Resize(West))
        ));
        assert!(matches!(
            press(140., 2.),
            Message::Player(_, Action::Resize(North))
        ));
        assert!(matches!(
            press(282., 178.),
            Message::Player(_, Action::Resize(SouthEast))
        ));
        assert!(matches!(press(141., 25.), Message::Player(_, Action::Next)));
        assert!(matches!(
            press(181., 25.),
            Message::Video(Video::MuteShared(2))
        ));
        assert!(matches!(
            press(221., 25.),
            Message::Player(_, Action::Return)
        ));
        assert!(matches!(
            press(261., 25.),
            Message::Player(_, Action::Close)
        ));
    }
}
