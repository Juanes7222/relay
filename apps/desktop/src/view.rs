mod art;
mod chat;
mod context;
mod discovery;
mod federation;
mod feedback;
mod identity;
mod player;
mod scenery;
mod settings;
mod sharing;
mod slash;
mod style;
mod transition;
mod voice;

use iced::{
    Alignment, Border, Element, Fill, Length,
    widget::{
        Space, button, checkbox, column, container, pick_list, row, scrollable, slider, text,
        tooltip,
    },
};
use relay_client_sdk::{
    Status,
    control::{Kind, Role},
};

use crate::{
    model::{AdminField, App, Field, MenuTarget, Message, Pane, Pref, device_label, scroll_id},
    remote::Change,
};
#[cfg(windows)]
pub(crate) use art::avatar_color;
use art::mark;
use feedback::{Effect, control};
use identity::avatar;
use scenery::landscape;
use settings::{manage, preferences, sessions};
use style::*;
pub use style::{palette_theme, theme};

type View<'a> = Element<'a, Message>;

pub fn window_view(app: &App, id: iced::window::Id) -> View<'_> {
    if id == app.windows.main {
        view(app)
    } else if app.windows.floating == Some(id) {
        player::floating(app, id)
    } else {
        Space::new().into()
    }
}

pub fn view(app: &App) -> View<'_> {
    if app.initializing {
        return container(quiet("Opening Relay…")).center(Fill).into();
    }
    if app.account.is_none() {
        return login(app);
    }
    if app.profile_setup().is_some() {
        return identity::setup(app);
    }
    let body = match app.pane {
        Pane::Chat => chat::conversation(app),
        Pane::Voice => voice::room(app),
        Pane::Manage | Pane::Channels | Pane::Commands | Pane::Members | Pane::JoinCommunity => {
            manage(app)
        }
        Pane::Preferences | Pane::Appearance => preferences(app),
        Pane::Profile | Pane::Connections | Pane::Sessions => sessions(app),
        Pane::Discover => discovery::page(app),
    };
    let theater = app.pane == Pane::Voice
        && app
            .call
            .as_ref()
            .is_some_and(|c| matches!(c.video.panel, crate::video::Panel::Theater(_)));
    let mut workspace = column![].width(Fill).height(Fill);
    if !theater {
        workspace = workspace.push(header(app)).push(divider());
    }
    if let Some(error) = &app.error {
        workspace = workspace.push(banner(app, error.clone(), None));
    } else if !app.online() {
        let status = match app.account.as_ref().map(|a| a.status) {
            Some(Status::UnsupportedProtocol) => "Incompatible server. Check for a Relay update.",
            Some(Status::Reconnecting) => "Reconnecting · Cached messages may be out of date.",
            _ => "Connecting · Cached messages may be out of date.",
        };
        workspace = workspace.push(
            container(
                row![icon(CLOUD_OFF), text(status).size(13)]
                    .spacing(9)
                    .align_y(Alignment::Center),
            )
            .padding([8, 20])
            .width(Fill)
            .style(|theme| surface(colors(theme).selected, 0.)),
        );
    }
    if let Some(change) = &app.confirmation {
        let prompt = match change {
            Change::DeleteChannel(_, id) => app
                .account
                .as_ref()
                .and_then(|a| a.catalog.channel(*id))
                .map(|c| format!("Delete the channel “{}”?", c.name)),
            Change::RemoveMember(_, id) => app
                .members
                .iter()
                .find(|m| m.user_id == *id)
                .map(|m| format!("Remove {} from this community?", m.username)),
            Change::RevokeSession(id) => Some(format!("Revoke session {}?", &id.to_string()[..8])),
            _ => None,
        };
        if let Some(prompt) = prompt {
            workspace = workspace.push(banner(app, prompt, Some(Message::Confirm)));
        }
    }
    if let Some((_, profile)) = &app.federation.peer {
        workspace = workspace.push(federation::peer_profile(app, profile.as_ref()));
    }
    workspace = workspace.push(transition::page(app, body));
    let mut main = row![].height(Fill);
    if !theater {
        main = main.push(navigation(app));
    }
    let mut page = column![main.push(workspace)];
    if let Some(call) = &app.call {
        page = page.push(divider()).push(voice::controls(app, call));
    }
    context::layer(app, page.height(Fill).into())
}

fn banner(app: &App, label: String, confirm: Option<Message>) -> View<'static> {
    let mut content = row![icon(CIRCLE_ALERT), text(label).size(14).width(Fill)]
        .spacing(10)
        .align_y(Alignment::Center);
    if let Some(action) = confirm {
        content = content.push(command("Confirm", action).style(paint(Tone::Danger)));
    }
    container(content.push(tool(app, X, "Dismiss", Message::Dismiss, Tone::Quiet)))
        .padding([6, 18])
        .width(Fill)
        .style(|theme| surface(colors(theme).danger.scale_alpha(0.10), 0.))
        .into()
}

fn presence() -> View<'static> {
    container(Space::new())
        .width(8)
        .height(8)
        .style(|theme| surface(colors(theme).live, 4.))
        .into()
}

fn divider() -> View<'static> {
    container(Space::new())
        .height(1)
        .width(Fill)
        .style(|theme| surface(colors(theme).line, 0.))
        .into()
}

fn vertical_scroll() -> scrollable::Direction {
    scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(4)
            .scroller_width(4)
            .margin(2),
    )
}

fn tool(
    app: &App,
    glyph: char,
    hint: impl Into<String>,
    action: Message,
    tone: Tone,
) -> View<'static> {
    tooltip(
        control(
            app,
            button(icon(glyph).size(18).width(36).height(36))
                .padding(0)
                .on_press(action),
            tone,
            Effect::Icon,
        ),
        text(hint.into()).size(13),
        tooltip::Position::FollowCursor,
    )
    .gap(9)
    .padding(8)
    .style(plate)
    .into()
}

fn logo(app: &App) -> View<'static> {
    row![
        mark(29., app.prefs.reduce_motion),
        heading("Relay", 23).font(BOLD)
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

fn login(app: &App) -> View<'_> {
    let form = &app.form;
    if form.managed_server && form.origin.is_empty() {
        return container(
            column![
                logo(app),
                heading("Server configuration error", 23),
                text(
                    app.error
                        .as_deref()
                        .unwrap_or("Check the configured server address.")
                )
                .style(text::danger),
            ]
            .spacing(12)
            .max_width(420),
        )
        .padding(24)
        .center(Fill)
        .into();
    }
    let sign_up = form.register;
    let open_registration = app.federation.open_registration();
    let directory = app.federation.directory.as_ref();
    let password_allowed = !sign_up || directory.is_none_or(|d| d.legacy_registration);
    let legacy = app.federation.legacy && password_allowed;
    let title = if sign_up {
        "Create your account"
    } else if open_registration && !legacy {
        "Continue to Relay"
    } else {
        "Welcome back"
    };
    let subtitle = if sign_up && legacy {
        "Enter your username and invitation code."
    } else if sign_up && !open_registration {
        "Enter your invitation code, then choose a provider."
    } else if open_registration && !legacy {
        "Choose a provider to sign in or create your account."
    } else {
        "Sign in to your community server."
    };
    let narrow = compact(app);
    let header = column![
        logo(app),
        column![
            heading(title, if narrow { 30 } else { 34 })
                .font(BOLD)
                .center(),
            quiet(subtitle).size(16).center(),
        ]
        .spacing(7)
        .align_x(Alignment::Center),
    ]
    .align_x(Alignment::Center)
    .spacing(if narrow { 15 } else { 26 })
    .width(Fill);
    let mut inputs = column![].spacing(if narrow { 13 } else { 18 });
    if legacy {
        inputs = inputs.push(
            column![
                heading("Username", 14),
                field("Your username", &form.username)
                    .icon(field_icon(USER_ROUND))
                    .on_input(|v| Message::AuthField(Field::Username, v))
                    .on_submit(Message::FocusNext),
            ]
            .spacing(7),
        );
    }
    if legacy {
        inputs = inputs.push(
            column![
                heading("Password", 14),
                field("Your password", &form.password)
                    .icon(field_icon(LOCK_KEYHOLE))
                    .secure(true)
                    .on_input(|v| Message::AuthField(Field::Password, v))
                    .on_submit(if sign_up {
                        Message::FocusNext
                    } else {
                        Message::Authenticate
                    }),
            ]
            .spacing(7),
        );
    }
    if sign_up && (legacy || !open_registration) {
        inputs = inputs.push(
            column![
                heading("Invitation code", 14),
                field("Paste your code", &form.invite)
                    .icon(field_icon(TICKET))
                    .secure(true)
                    .on_input(|v| Message::AuthField(Field::Invite, v))
                    .on_submit(if legacy {
                        Message::Authenticate
                    } else {
                        Message::FocusNext
                    }),
            ]
            .spacing(7),
        );
    }
    if !form.managed_server {
        let mut servers = column![
            row![
                heading("Server address", 14).width(Fill),
                button(
                    row![
                        icon(if form.show_voice { X } else { PLUS }).size(14),
                        text(if form.show_voice {
                            "Hide voice server"
                        } else if form.voice.is_empty() {
                            "Voice server"
                        } else {
                            "Custom voice server"
                        })
                        .font(MEDIUM)
                        .size(13)
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center)
                )
                .style(paint(Tone::Link))
                .padding([2, 4])
                .on_press(Message::ToggleVoiceServer)
            ]
            .align_y(Alignment::Center),
            field("https://relay.example.com", &form.origin)
                .icon(field_icon(SERVER))
                .on_input(|v| Message::AuthField(Field::Origin, v))
                .on_submit(Message::Federated(
                    crate::model::federation::Event::LoadProviders
                )),
        ]
        .spacing(7);
        if form.show_voice {
            servers = servers
                .push(
                    field("Voice server (optional)", &form.voice)
                        .icon(field_icon(HEADPHONES))
                        .on_input(|v| Message::AuthField(Field::Voice, v))
                        .on_submit(if legacy {
                            Message::Authenticate
                        } else {
                            Message::FocusNext
                        }),
                )
                .push(quiet("Leave blank to use the server default."));
        }
        inputs = inputs.push(servers);
    }
    if let Some(error) = &app.error {
        inputs = inputs.push(
            row![
                icon(CIRCLE_ALERT).style(text::danger),
                text(error).size(14).style(text::danger).width(Fill)
            ]
            .spacing(9)
            .align_y(Alignment::Center),
        );
    }
    if let Some(waiting) = &app.federation.waiting {
        inputs = inputs.push(federation::browser_attempt(
            waiting,
            app.federation.notice.as_deref(),
        ));
    } else if app.federation.starting {
        inputs = inputs.push(quiet("Preparing browser sign-in…"));
    } else if legacy {
        let submit = if app.busy {
            "Connecting…"
        } else if sign_up {
            "Create account with a password"
        } else {
            "Sign in with a password"
        };
        inputs = inputs.push(
            button(text(submit).size(15).font(BOLD).width(Fill).center())
                .style(paint(Tone::Primary))
                .on_press_maybe((!app.busy).then_some(Message::Authenticate))
                .padding(13)
                .width(Fill),
        );
    } else {
        inputs = inputs.push(federation::sign_in_options(app));
    }
    if app.federation.waiting.is_none() && !app.federation.starting {
        let has_providers = directory.is_none_or(|d| !d.providers.is_empty());
        if password_allowed && has_providers {
            inputs = inputs.push(
                row![divider(), quiet("or").size(14), divider()]
                    .align_y(Alignment::Center)
                    .spacing(14),
            );
        }
        if password_allowed && (!legacy || has_providers) {
            inputs = inputs.push(switch_login_method(app));
        }
        if crate::vault::AVAILABLE {
            inputs = inputs.push(
                container(
                    checkbox(form.remember)
                        .label("Keep me signed in")
                        .size(17)
                        .spacing(9)
                        .text_size(14)
                        .on_toggle_maybe((!app.busy).then_some(Message::Remember))
                        .style(session_checkbox),
                )
                .center_x(Fill),
            );
        }
    }
    let mut content = column![header, inputs].spacing(if narrow { 19 } else { 30 });
    if sign_up || !open_registration || legacy || directory.is_some_and(|d| d.legacy_registration) {
        content = content.push(
            container(
                row![
                    quiet(if sign_up {
                        "Already registered?"
                    } else {
                        "New to Relay?"
                    })
                    .size(14),
                    button(
                        text(if sign_up {
                            "Sign in"
                        } else if open_registration {
                            "Create an account"
                        } else {
                            "Register with invite"
                        })
                        .font(BOLD)
                        .size(14)
                    )
                    .padding([5, 6])
                    .style(paint(Tone::Link))
                    .on_press_maybe((!app.busy).then_some(Message::ToggleRegister)),
                ]
                .align_y(Alignment::Center),
            )
            .center_x(Fill),
        );
    }
    let form = container(
        container(
            scrollable(container(content).padding([if narrow { 16 } else { 26 }, 22]))
                .direction(vertical_scroll()),
        )
        .max_width(436),
    )
    .center(Fill);
    if narrow {
        return form.into();
    }
    row![
        container(landscape(app.motion_enabled()))
            .width(Length::FillPortion(46))
            .height(Fill),
        container(form).width(Length::FillPortion(54)).height(Fill)
    ]
    .into()
}

fn switch_login_method(app: &App) -> View<'static> {
    let (glyph, label) = match (app.federation.legacy, app.form.register) {
        (true, _) => (GLOBE, "Use a provider"),
        (false, true) => (LOCK_KEYHOLE, "Use password registration"),
        (false, false) => (LOCK_KEYHOLE, "Use an existing password"),
    };
    let switch = button(
        container(
            row![icon(glyph), text(label).size(15).font(MEDIUM)]
                .align_y(Alignment::Center)
                .spacing(10),
        )
        .center_x(Fill),
    )
    .padding([13, 38])
    .style(paint(Tone::Selected))
    .on_press_maybe((!app.busy).then_some(Message::Federated(
        crate::model::federation::Event::ToggleLegacy,
    )));
    art::with_arrow(switch, !app.busy && app.motion_enabled())
}

fn compact(app: &App) -> bool {
    !app.people_available()
}

fn navigation(app: &App) -> View<'_> {
    let Some(account) = &app.account else {
        return Space::new().into();
    };
    let selected = app.selected_community();
    let name = selected.map_or("Communities", |c| c.name.as_str());
    let top = row![
        logo(app),
        Space::new().width(Fill),
        tool(
            app,
            PLUS,
            "Create or join a community",
            Message::Pane(Pane::JoinCommunity),
            Tone::Quiet
        )
    ]
    .align_y(Alignment::Center);
    let mut selector = column![].width(Fill);
    if !compact(app) && selected.is_some() {
        selector = selector.push(
            container(identity::banner(
                app,
                selected.and_then(|c| c.banner_id),
                false,
            ))
            .height(76)
            .width(Fill),
        );
    }
    let selector = selector.push(
        container(
            row![
                identity::community_icon(app, selected.and_then(|c| c.picture_id), 26.),
                heading(name, 16).width(Fill),
                art::disclosure(app.show_communities, app.motion_enabled())
            ]
            .align_y(Alignment::Center)
            .spacing(7),
        )
        .padding([11, 12]),
    );
    let selector = control(
        app,
        button(selector)
            .padding(0)
            .width(Fill)
            .on_press(Message::ToggleCommunities),
        if app.show_communities {
            Tone::Selected
        } else {
            Tone::Quiet
        },
        Effect::Control,
    );
    let mut items = column![container(selector).style(plate)].spacing(3);
    if app.show_communities {
        for community in &account.catalog.communities {
            let active = Some(community.id) == app.community;
            items = items.push(nav_item(
                app,
                if active { CHECK } else { GLOBE },
                &community.name,
                if active { Tone::Selected } else { Tone::Quiet },
                Message::Community(community.id),
            ));
        }
        items = items
            .push(nav_item(
                app,
                PLUS,
                "Create or join",
                Tone::Quiet,
                Message::Pane(Pane::JoinCommunity),
            ))
            .push(divider());
    }
    let channels = app
        .community
        .and_then(|id| account.catalog.channels.get(&id));
    for kind in [Kind::Text, Kind::Voice] {
        let label = if kind == Kind::Text {
            "Text channels"
        } else {
            "Voice rooms"
        };
        items = items.push(
            container(quiet(label.to_uppercase()).font(BOLD).size(11))
                .padding(iced::Padding::new(9.).top(18.).bottom(4.)),
        );
        let mut empty = true;
        for channel in channels.into_iter().flatten().filter(|ch| ch.kind == kind) {
            empty = false;
            let joined = app
                .call
                .as_ref()
                .is_some_and(|call| call.handle.channel == channel.id);
            let (glyph, tone, action) = if kind == Kind::Text {
                let active = app.channel == Some(channel.id) && app.pane == Pane::Chat;
                (
                    HASH,
                    if active { Tone::Selected } else { Tone::Quiet },
                    Message::Channel(channel.id),
                )
            } else {
                (
                    if joined { AUDIO_LINES } else { VOLUME_2 },
                    if joined { Tone::Live } else { Tone::Quiet },
                    Message::Join(channel.id),
                )
            };
            let item = context::area(
                nav_item(app, glyph, &channel.name, tone, action),
                MenuTarget::Channel(channel.id),
            );
            if matches!(tone, Tone::Selected) {
                items = items.push(iced::widget::stack![
                    item,
                    container(art::selection(app.prefs.reduce_motion)).center_y(Fill)
                ]);
            } else {
                items = items.push(item);
            }
            if joined && let Some(call) = &app.call {
                for id in &call.roster {
                    if let Some(member) = app.members.iter().find(|m| m.user_id.to_string() == *id)
                    {
                        let mut participant = row![
                            avatar(app, id, 21.),
                            quiet(member.display_name.as_ref().unwrap_or(&member.username))
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center);
                        let speaking = if member.user_id == account.profile.user.id {
                            call.local_speaking()
                        } else {
                            call.audible(id)
                        };
                        if call.gains.get(id) == Some(&0.) {
                            participant =
                                participant.push(icon(VOLUME_X).size(14).style(text::danger));
                        } else if speaking {
                            participant =
                                participant.push(icon(AUDIO_LINES).size(14).style(text::success));
                        }
                        items = items.push(context::area(
                            container(participant).padding([2, 20]).width(Fill),
                            MenuTarget::Member(member.user_id),
                        ));
                    }
                }
            }
        }
        if empty {
            items = items.push(container(quiet("None yet")).padding([5, 10]));
        }
    }
    let mut menu = column![].spacing(3);
    let mut tools = row![].spacing(8);
    for (glyph, label, pane, selected) in [
        (
            SEARCH,
            "Discover",
            Pane::Discover,
            app.pane == Pane::Discover,
        ),
        (
            SETTINGS_2,
            "Community settings",
            Pane::Manage,
            matches!(
                app.pane,
                Pane::Manage
                    | Pane::Channels
                    | Pane::Commands
                    | Pane::Members
                    | Pane::JoinCommunity
            ),
        ),
        (
            USER_ROUND,
            "Profile & sessions",
            Pane::Profile,
            matches!(app.pane, Pane::Profile | Pane::Connections | Pane::Sessions),
        ),
    ] {
        let tone = if selected {
            Tone::Selected
        } else {
            Tone::Quiet
        };
        if compact(app) {
            tools = tools.push(tool(app, glyph, label, Message::Pane(pane), tone));
        } else {
            menu = menu.push(nav_item(app, glyph, label, tone, Message::Pane(pane)));
        }
    }
    let menu: View = if compact(app) {
        tools.into()
    } else {
        menu.into()
    };
    let user = &account.profile.user;
    let profile = row![
        button(avatar(app, &user.id.to_string(), 35.))
            .padding(0)
            .style(button::text)
            .on_press(Message::Pane(Pane::Profile)),
        column![
            heading(user.display_name.as_ref().unwrap_or(&user.username), 14)
                .wrapping(text::Wrapping::None),
            quiet(if app.online() { "Online" } else { "Offline" })
                .size(12)
                .style(if app.online() {
                    text::success
                } else {
                    text::secondary
                })
        ]
        .spacing(2)
        .width(Fill),
        tool(
            app,
            SETTINGS,
            "Preferences",
            Message::Pane(Pane::Preferences),
            if matches!(app.pane, Pane::Preferences | Pane::Appearance) {
                Tone::Selected
            } else {
                Tone::Quiet
            }
        )
    ]
    .spacing(9)
    .align_y(Alignment::Center);
    container(
        column![
            container(top).padding([0, 5]).center_y(42),
            scrollable(items.padding(iced::Padding::default().right(8.)))
                .direction(vertical_scroll())
                .height(Fill),
            menu,
            divider(),
            container(profile).padding([5, 5]),
        ]
        .spacing(if compact(app) { 4 } else { 9 }),
    )
    .padding(iced::Padding::from([10, 14]).right(6.))
    .width(if compact(app) { 194 } else { 250 })
    .height(Fill)
    .style(|theme| surface(colors(theme).sidebar, 0.))
    .into()
}

fn nav_item(app: &App, glyph: char, label: &str, tone: Tone, action: Message) -> View<'static> {
    let leading = if let Message::Community(id) = &action {
        let key = app
            .account
            .as_ref()
            .and_then(|a| a.catalog.communities.iter().find(|c| c.id == *id))
            .and_then(|c| c.picture_id);
        identity::community_icon(app, key, 22.)
    } else {
        icon(glyph).size(18).width(20).into()
    };
    control(
        app,
        button(
            row![
                leading,
                text(label.to_owned()).size(15).font(MEDIUM).width(Fill)
            ]
            .spacing(11)
            .align_y(Alignment::Center),
        )
        .width(Fill)
        .padding([7, 10])
        .on_press(action),
        tone,
        Effect::Navigation,
    )
}

fn header(app: &App) -> View<'_> {
    let (glyph, title) = match app.pane {
        Pane::Chat => (
            HASH,
            app.current_channel()
                .map_or("Conversations", |c| c.name.as_str()),
        ),
        Pane::Voice => (
            AUDIO_LINES,
            app.call
                .as_ref()
                .and_then(|call| app.account.as_ref()?.catalog.channel(call.handle.channel))
                .map_or("Voice", |c| c.name.as_str()),
        ),
        Pane::Manage | Pane::Channels | Pane::Commands | Pane::Members | Pane::JoinCommunity => (
            SETTINGS_2,
            if compact(app) {
                "Community"
            } else {
                "Community settings"
            },
        ),
        Pane::Preferences | Pane::Appearance => (SETTINGS, "Preferences"),
        Pane::Profile | Pane::Connections | Pane::Sessions => (USER_ROUND, "Profile & sessions"),
        Pane::Discover => (SEARCH, "Discover"),
    };
    let mut bar = row![
        icon(glyph).size(20).style(text::primary),
        heading(title, 20).font(BOLD).width(Fill)
    ]
    .align_y(Alignment::Center)
    .spacing(10);
    if app.pane == Pane::Chat && app.channel.is_some() {
        if app.online() {
            bar = bar.push(
                row![
                    presence(),
                    quiet(format!("{} here", app.chat.online.len())).font(MEDIUM)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        if !compact(app) && app.search.is_none() {
            bar = bar.push(control(
                app,
                button(
                    row![
                        icon(SEARCH).size(16),
                        text("Search").size(14).font(MEDIUM),
                        Space::new().width(16),
                        container(quiet("Ctrl F").font(MEDIUM).size(11))
                            .padding([2, 6])
                            .style(|theme| surface(colors(theme).base, 5.))
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([7, 10])
                .height(36)
                .on_press(Message::Find),
                Tone::Subtle,
                Effect::Control,
            ));
        } else {
            bar = bar.push(tool(
                app,
                SEARCH,
                "Find in loaded messages",
                Message::ToggleSearch,
                if app.search.is_some() {
                    Tone::Selected
                } else {
                    Tone::Quiet
                },
            ));
        }
        if !compact(app) {
            bar = bar.push(tool(
                app,
                USERS,
                "Toggle members",
                Message::TogglePeople,
                if app.people_visible() {
                    Tone::Selected
                } else {
                    Tone::Quiet
                },
            ));
        }
    } else if matches!(app.pane, Pane::Profile | Pane::Connections | Pane::Sessions) {
        bar = bar.push(
            button(
                row![icon(LOG_OUT), text("Sign out").size(14)]
                    .spacing(8)
                    .align_y(Alignment::Center),
            )
            .padding([9, 14])
            .on_press(Message::Logout)
            .style(paint(Tone::Danger)),
        );
    } else if matches!(app.pane, Pane::Preferences | Pane::Appearance) {
        bar = bar.push(command("Quit Relay", Message::Quit));
    } else if app.pane == Pane::Voice {
        if let Some(notice) = voice::notice(app) {
            bar = bar.push(notice);
        }
        if let Some(call) = &app.call
            && call.video.available
            && call.video.panel == crate::video::Panel::Room
        {
            bar = bar.push(sharing::open_button(app, &call.video));
        }
        bar = bar.push(tool(
            app,
            ACTIVITY,
            "Connection diagnostics",
            Message::Diagnostics,
            if app.diagnostics {
                Tone::Selected
            } else {
                Tone::Quiet
            },
        ));
    }
    container(bar)
        .padding([12, 22])
        .center_y(62)
        .width(Fill)
        .into()
}

fn section(content: View<'_>) -> View<'_> {
    container(content)
        .padding(20)
        .width(Fill)
        .style(plate)
        .into()
}
