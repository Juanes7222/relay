use super::*;
use iced::{
    Color, Point, Rectangle, Renderer, Shadow, Size, Theme, Vector, mouse,
    widget::{canvas, column, mouse_area, opaque, pin, stack},
};

const WIDTH: f32 = 226.;
const MARGIN: f32 = 10.;

pub(super) fn area<'a>(content: impl Into<View<'a>>, target: MenuTarget) -> View<'a> {
    mouse_area(content)
        .on_right_press(Message::ShowMenu(target))
        .into()
}

// Observe just the press in window coordinates. Nested scrollables translate their own cursor.
struct Capture {
    open: bool,
    animating: bool,
}

impl canvas::Program<Message> for Capture {
    type State = ();

    fn update(
        &self,
        _: &mut (),
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        use canvas::{Action, Event};
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) if !self.open => {
                Some(Action::publish(Message::MenuAnchor(
                    cursor.position_in(bounds)?,
                    bounds.size(),
                )))
            }
            Event::Mouse(mouse::Event::ButtonPressed(_) | mouse::Event::WheelScrolled { .. })
                if self.open =>
            {
                Some(Action::publish(Message::CloseMenu).and_capture())
            }
            Event::Keyboard(_) if self.open => Some(Action::capture()),
            Event::Window(iced::window::Event::RedrawRequested(now)) if self.animating => {
                Some(Action::publish(Message::MenuFrame(*now)))
            }
            _ => None,
        }
    }

    fn mouse_interaction(&self, _: &(), _: Rectangle, _: mouse::Cursor) -> mouse::Interaction {
        if self.open {
            mouse::Interaction::Idle
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        _: &(),
        _: &Renderer,
        _: &Theme,
        _: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        Vec::new()
    }
}

fn position(anchor: Point, bounds: Size, height: f32) -> Point {
    let place = |at: f32, limit: f32, length: f32| {
        let end = (limit - length - MARGIN).max(MARGIN);
        if at <= end {
            at.max(MARGIN)
        } else {
            (at - length).clamp(MARGIN, end)
        }
    };
    Point::new(
        place(anchor.x, bounds.width, WIDTH),
        place(anchor.y, bounds.height, height),
    )
}

pub(super) fn layer<'a>(app: &App, page: View<'a>) -> View<'a> {
    let popup = app.menu.target.and_then(|target| menu(app, target));
    let capture = canvas::Canvas::new(Capture {
        open: popup.is_some(),
        animating: popup.is_some() && app.menu.offset > 0.,
    })
    .width(Fill)
    .height(Fill);
    let mut layers = stack![page, capture];
    if let Some((content, height)) = popup {
        let mut point = position(app.menu.anchor, app.menu.bounds, height);
        point.y -= app.menu.offset;
        let card = container(content).padding(6).width(WIDTH).style(|theme| {
            let c = colors(theme);
            container::Style {
                border: Border::default().color(c.line).rounded(12).width(1),
                shadow: Shadow {
                    color: Color::BLACK.scale_alpha(0.22),
                    offset: Vector::new(0., 6.),
                    blur_radius: 22.,
                },
                ..surface(c.raised, 12.)
            }
        });
        layers = layers.push(pin(opaque(card)).position(point));
    }
    layers.into()
}

fn item(app: &App, glyph: char, label: &str, action: Message) -> View<'static> {
    control(
        app,
        button(
            row![
                icon(glyph).size(16).width(20),
                text(label.to_owned()).size(14).font(MEDIUM)
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .width(Fill)
        .height(36)
        .padding([8, 10])
        .on_press(Message::MenuAction(Box::new(action))),
        Tone::Menu,
        Effect::Navigation,
    )
}

fn menu(app: &App, target: MenuTarget) -> Option<(View<'static>, f32)> {
    use crate::settings::ChannelAlerts;
    let account = app.account.as_ref()?;
    let item = |glyph, label, action| item(app, glyph, label, action);
    let mut items = Vec::new();
    let mut extra = 0.;
    match target {
        MenuTarget::Message(seq) => {
            let line = app.text_line(seq)?;
            let username = app
                .member(&line.author_id)
                .map_or(&line.author, |m| &m.username);
            items.push(item(COPY, "Copy message", Message::Copy(line.body.clone())));
            items.push(item(AUDIO_LINES, "Reply", Message::ReplyTo(seq)));
            if app.can_edit_text(line) {
                items.push(item(PENCIL, "Edit message", Message::EditText(seq)));
            }
            items.push(item(
                USER_ROUND,
                "Copy username",
                Message::Copy(username.clone()),
            ));
            items.push(item(
                SEARCH,
                "Search by author",
                Message::FindAuthor(username.clone()),
            ));
        }
        MenuTarget::Channel(id) => {
            let channel = account.catalog.channel(id)?;
            let direct = account.catalog.is_direct(id);
            if !direct && app.community != Some(channel.community_id) {
                return None;
            }
            if channel.kind == Kind::Text {
                items.push(item(HASH, "Open channel", Message::Channel(id)));
                if app.channel == Some(id) && app.pane == Pane::Chat {
                    items.push(item(SEARCH, "Search messages", Message::Find));
                }
                if app.activity.counts(id).0 > 0 {
                    items.push(item(CHECK, "Mark as read", Message::MarkChannelRead(id)));
                }
                let current = app.channel_alerts(id);
                for (mode, glyph, label) in [
                    (ChannelAlerts::All, VOLUME_2, "Notify all messages"),
                    (
                        ChannelAlerts::MentionsOnly,
                        USER_ROUND,
                        "Notify mentions only",
                    ),
                    (ChannelAlerts::Muted, VOLUME_X, "Mute notifications"),
                ] {
                    items.push(item(
                        if mode == current { CHECK } else { glyph },
                        label,
                        Message::ChannelAlerts(id, mode),
                    ));
                }
            } else if app.call.as_ref().is_some_and(|c| c.handle.channel == id) {
                items.push(item(AUDIO_LINES, "Show room", Message::Pane(Pane::Voice)));
                items.push(item(PHONE_OFF, "Leave room", Message::Leave));
            } else {
                items.push(item(PHONE, "Join group call", Message::Join(id)));
                items.push(item(
                    AUDIO_LINES,
                    "Join direct (LAN/VPN)",
                    Message::JoinDirect(id),
                ));
            }
            items.push(item(
                COPY,
                "Copy channel name",
                Message::Copy(channel.name.clone()),
            ));
            if !direct && app.community_role().is_some_and(|r| r >= Role::Admin) {
                items.push(item(PENCIL, "Edit channel", Message::EditChannel(id)));
            }
        }
        MenuTarget::Member(uid) => {
            let id = uid.to_string();
            let member = app.members.iter().find(|m| m.user_id == uid)?;
            let username = &member.username;
            items.push(
                container(
                    row![
                        avatar(app, &id, 26.),
                        heading(username, 15)
                            .width(Fill)
                            .wrapping(text::Wrapping::None)
                    ]
                    .align_y(Alignment::Center)
                    .spacing(9),
                )
                .padding([5, 10])
                .height(36)
                .clip(true)
                .into(),
            );
            if uid != account.profile.user.id && app.pane == Pane::Chat && app.channel.is_some() {
                items.push(item(
                    USER_ROUND,
                    "Mention in composer",
                    Message::Mention(username.clone()),
                ));
            }
            if uid != account.profile.user.id
                && let Some(call) = app.call.as_ref().filter(|call| {
                    if call.roster.is_empty() {
                        call.audio.participants.contains(&id)
                    } else {
                        call.roster.contains(&id)
                    }
                })
            {
                let gain = call.gains.get(&id).copied().unwrap_or(1.);
                let source = id.clone();
                let level = column![
                    row![
                        heading("User volume", 14).width(Fill),
                        quiet(format!("{:.0}%", gain * 100.))
                    ],
                    slider(0.0..=2., gain, move |value| Message::Gain(
                        source.clone(),
                        value
                    ))
                    .step(0.05_f32),
                ]
                .spacing(6);
                items.push(container(level).padding([8, 10]).height(68).into());
                extra += 32.;
                items.push(if gain == 0. {
                    item(VOLUME_2, "Set volume to 100%", Message::Gain(id, 1.))
                } else {
                    item(VOLUME_X, "Mute for me", Message::Gain(id, 0.))
                });
            }
            items.push(item(
                USER_ROUND,
                "View profile",
                Message::Federated(crate::model::federation::Event::SeeProfile(uid)),
            ));
            items.push(item(COPY, "Copy username", Message::Copy(username.clone())));
            if app.pane == Pane::Chat && app.channel.is_some() {
                items.push(item(
                    SEARCH,
                    "Find messages",
                    Message::FindAuthor(username.clone()),
                ));
            }
        }
        MenuTarget::Audio => {
            let call = app.call.as_ref()?;
            items.push(item(
                if call.microphone { MIC_OFF } else { MIC },
                if call.microphone {
                    "Turn microphone off"
                } else {
                    "Enable microphone"
                },
                Message::Mic,
            ));
            items.push(item(
                KEYBOARD,
                if app.prefs.push_to_talk {
                    "Disable push-to-talk"
                } else {
                    "Enable push-to-talk"
                },
                Message::Pref(Pref::PushToTalk(!app.prefs.push_to_talk)),
            ));
            items.push(item(
                SETTINGS_2,
                "Audio settings",
                Message::Pane(Pane::Preferences),
            ));
        }
    }
    let height = 12. + 36. * items.len() as f32 + extra;
    Some((column(items).width(Fill).into(), height))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_stays_inside_the_smallest_scaled_window() {
        let bounds = Size::new(760. / 1.35, 540. / 1.35);
        for anchor in [
            Point::ORIGIN,
            Point::new(400., 300.),
            Point::new(bounds.width, bounds.height),
        ] {
            let origin = position(anchor, bounds, 224.);
            assert!(origin.x >= MARGIN && origin.x + WIDTH <= bounds.width);
            assert!(origin.y >= MARGIN && origin.y + 224. <= bounds.height);
        }
    }
}
