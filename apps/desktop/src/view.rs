mod art;
mod chat;
mod community;
mod connection;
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
#[cfg(any(windows, test))]
pub(crate) use style::{HEADPHONE_OFF, MIC_OFF, VOLUME_X};
pub use style::{palette_theme, theme};
#[cfg(any(windows, test))]
pub(crate) use voice::audio_badges;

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
        Pane::Manage | Pane::Channels | Pane::Commands | Pane::Members => manage(app),
        Pane::JoinCommunity => community::add(app),
        Pane::Preferences | Pane::Shortcuts | Pane::Appearance | Pane::Desktop => preferences(app),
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
    let add = Message::Pane(Pane::JoinCommunity);
    let add_tone = if app.pane == Pane::JoinCommunity {
        Tone::Selected
    } else {
        Tone::Quiet
    };
    let add_button = if compact(app) {
        tool(app, PLUS, "Create or join a community", add, add_tone)
    } else {
        control(
            app,
            button(
                row![
                    icon(PLUS).size(15),
                    text("Create or join").size(13).font(MEDIUM)
                ]
                .align_y(Alignment::Center)
                .spacing(4),
            )
            .padding([7, 8])
            .on_press(add),
            if app.pane == Pane::JoinCommunity {
                add_tone
            } else {
                Tone::Subtle
            },
            Effect::Control,
        )
    };
    let top = row![logo(app), Space::new().width(Fill), add_button].align_y(Alignment::Center);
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
    let (unread_elsewhere, mentions_elsewhere) = account
        .catalog
        .communities
        .iter()
        .filter(|community| Some(community.id) != app.community)
        .map(|community| app.community_activity(community.id))
        .fold((0u32, 0u32), |(total, mentions), (u, m)| {
            (total.saturating_add(u), mentions.saturating_add(m))
        });
    let other_activity = if mentions_elsewhere > 0 {
        activity_badge(mentions_elsewhere, true)
    } else if unread_elsewhere > 0 {
        activity_badge(unread_elsewhere, false)
    } else {
        Space::new().into()
    };
    let selector = selector.push(
        container(
            row![
                identity::community_icon(app, selected.and_then(|c| c.picture_id), 26.),
                clipped_name(name, 16),
                other_activity,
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
    if !account.catalog.direct_threads.is_empty() {
        items = items.push(
            container(quiet("Direct messages").font(BOLD).size(13))
                .padding(iced::Padding::default().left(10.).top(15.).bottom(3.)),
        );
        for thread in &account.catalog.direct_threads {
            let active = app.channel == Some(thread.id) && app.pane == Pane::Chat;
            items = items.push(context::area(
                nav_item(
                    app,
                    USER_ROUND,
                    &thread.username,
                    if active { Tone::Selected } else { Tone::Quiet },
                    Message::Channel(thread.id),
                ),
                MenuTarget::Channel(thread.id),
            ));
        }
    }
    let channels = app
        .community
        .and_then(|id| account.catalog.channels.get(&id));
    let manager = app.community_role() >= Some(Role::Admin);
    for kind in [Kind::Text, Kind::Voice] {
        if selected.is_none() {
            break;
        }
        let (label, create) = match kind {
            Kind::Text => ("Text channels", "Add text channel"),
            Kind::Voice => ("Voice rooms", "Add voice room"),
        };
        let mut group =
            row![quiet(label).font(BOLD).size(13).width(Fill)].align_y(Alignment::Center);
        let mut group_channels = channels
            .into_iter()
            .flatten()
            .filter(|ch| ch.kind == kind)
            .peekable();
        let populated = group_channels.peek().is_some();
        if manager && populated {
            group = group.push(
                tooltip(
                    button(icon(PLUS).size(16).width(26).height(26))
                        .padding(0)
                        .style(paint(Tone::Quiet))
                        .on_press(Message::NewChannel(kind)),
                    text(create).size(13),
                    tooltip::Position::FollowCursor,
                )
                .style(plate)
                .padding(8),
            );
        }
        items = items.push(
            container(group).padding(
                iced::Padding::default()
                    .left(10.)
                    .right(6.)
                    .top(15.)
                    .bottom(3.),
            ),
        );
        for channel in group_channels {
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
                            clipped_name(
                                member.display_name.as_ref().unwrap_or(&member.username),
                                13
                            )
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center);
                        let local = member.user_id == account.profile.user.id;
                        let speaking = if local {
                            call.local_speaking()
                        } else {
                            call.audible(id)
                        };
                        for glyph in voice::audio_badges(call, id, local).into_iter().flatten() {
                            participant = participant.push(voice::badge(glyph, 14));
                        }
                        if speaking {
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
        if !populated {
            if manager {
                items = items.push(nav_item(
                    app,
                    PLUS,
                    create,
                    Tone::Link,
                    Message::NewChannel(kind),
                ));
            } else {
                items = items.push(container(quiet("No access yet")).padding([5, 10]));
            }
        }
    }
    if selected.is_none() && !app.show_communities {
        items = items.push(nav_item(
            app,
            PLUS,
            "Create or join",
            Tone::Link,
            Message::Pane(Pane::JoinCommunity),
        ));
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
                Pane::Manage | Pane::Channels | Pane::Commands | Pane::Members
            ),
        ),
        (
            USER_ROUND,
            "Profile & sessions",
            Pane::Profile,
            matches!(app.pane, Pane::Profile | Pane::Connections | Pane::Sessions),
        ),
    ] {
        if pane == Pane::Manage && app.community.is_none() {
            continue;
        }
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
    let user_label = user.display_name.as_ref().unwrap_or(&user.username);
    let profile = row![
        button(avatar(app, &user.id.to_string(), 35.))
            .padding(0)
            .style(button::text)
            .on_press(Message::Pane(Pane::Profile)),
        column![
            sidebar_name(user_label, compact(app)),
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
            if matches!(
                app.pane,
                Pane::Preferences | Pane::Shortcuts | Pane::Appearance | Pane::Desktop
            ) {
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

fn sidebar_name(name: &str, compact: bool) -> View<'static> {
    let limit = if compact { 8 } else { 15 };
    let label = if let Some((end, _)) = name.char_indices().nth(limit) {
        format!("{}…", &name[..end])
    } else {
        name.to_owned()
    };
    name_hint(label, name, 14)
}

fn clipped_name(name: &str, size: u32) -> View<'static> {
    name_hint(name.to_owned(), name, size)
}

fn name_hint(label: String, name: &str, size: u32) -> View<'static> {
    tooltip(
        container(heading(label, size).wrapping(text::Wrapping::None))
            .width(Fill)
            .clip(true),
        text(name.to_owned())
            .size(13)
            .wrapping(text::Wrapping::WordOrGlyph),
        tooltip::Position::FollowCursor,
    )
    .padding(7)
    .gap(8)
    .style(plate)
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
    let (unread, mentions, muted) = if let Message::Channel(id) = &action {
        let (unread, mentions) = app.activity.counts(*id);
        (
            unread,
            mentions,
            app.channel_alerts(*id) == crate::settings::ChannelAlerts::Muted,
        )
    } else if let Message::Community(id) = &action {
        let (unread, mentions) = app.community_activity(*id);
        (unread, mentions, false)
    } else {
        (0, 0, false)
    };
    let mut content = row![
        leading,
        text(label.to_owned())
            .size(14)
            .font(if unread > 0 { BOLD } else { MEDIUM })
            .width(Fill)
            .wrapping(text::Wrapping::WordOrGlyph)
    ]
    .spacing(7)
    .align_y(Alignment::Center);
    if muted {
        content = content.push(tooltip(
            icon(VOLUME_X).size(14),
            text("Channel notifications muted").size(12),
            tooltip::Position::FollowCursor,
        ));
    }
    if mentions > 0 {
        content = content.push(activity_badge(mentions, true));
    }
    if unread > 0 {
        content = content.push(activity_badge(unread, false));
    }
    control(
        app,
        button(content)
            .width(Fill)
            .padding([7, 10])
            .on_press(action),
        tone,
        Effect::Navigation,
    )
}

fn activity_badge(count: u32, mention: bool) -> View<'static> {
    let count = if count >= relay_protocol::control::ACTIVITY_COUNT_LIMIT {
        "99+".to_owned()
    } else {
        count.to_string()
    };
    tooltip(
        container(
            text(if mention { format!("@{count}") } else { count })
                .size(12)
                .font(BOLD),
        )
        .padding([1, 5])
        .style(move |theme| {
            let c = colors(theme);
            container::Style {
                text_color: Some(if mention { c.accent } else { c.title }),
                ..surface(if mention { c.selected } else { c.hover }, 6.)
            }
        }),
        text(if mention {
            "Unread mentions"
        } else {
            "Unread messages"
        })
        .size(12),
        tooltip::Position::FollowCursor,
    )
    .into()
}

fn header(app: &App) -> View<'_> {
    let (glyph, title) = match app.pane {
        Pane::Chat => (
            if app.is_direct_chat() {
                USER_ROUND
            } else {
                HASH
            },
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
        Pane::JoinCommunity => (PLUS, "Add community"),
        Pane::Manage | Pane::Channels | Pane::Commands | Pane::Members => (
            SETTINGS_2,
            if compact(app) {
                "Community"
            } else {
                "Community settings"
            },
        ),
        Pane::Preferences | Pane::Shortcuts | Pane::Appearance | Pane::Desktop => {
            (SETTINGS, "Preferences")
        }
        Pane::Profile | Pane::Connections | Pane::Sessions => (USER_ROUND, "Profile & sessions"),
        Pane::Discover => (SEARCH, "Discover"),
    };
    let mut bar = row![
        icon(glyph).size(20).style(text::primary),
        heading(title, 20).font(BOLD).width(Fill)
    ]
    .align_y(Alignment::Center)
    .spacing(10);
    if matches!(
        app.pane,
        Pane::Manage | Pane::Members | Pane::Channels | Pane::Commands
    ) && let Some(community) = app.selected_community()
    {
        bar = row![
            icon(glyph).size(18).style(text::primary),
            quiet(title).size(15).font(MEDIUM),
            icon(CHEVRON_RIGHT).size(15),
            clipped_name(&community.name, 17)
        ]
        .align_y(Alignment::Center)
        .spacing(10);
    }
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
                "Search channel history",
                Message::ToggleSearch,
                if app.search.is_some() {
                    Tone::Selected
                } else {
                    Tone::Quiet
                },
            ));
        }
        if !compact(app) && !app.is_direct_chat() {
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
            .style(paint(Tone::Quiet)),
        );
    } else if app.pane == Pane::Desktop {
        bar = bar.push(command("Quit Relay", Message::Quit).style(paint(Tone::Quiet)));
    } else if app.pane == Pane::Voice {
        if !compact(app)
            && let Some(notice) = voice::notice(app)
        {
            bar = bar.push(notice);
        }
        if let Some(call) = &app.call
            && sharing::unavailable(call).is_none()
            && call
                .video
                .request
                .capture
                .iter()
                .flatten()
                .any(|source| source.live)
            && call.video.panel == crate::video::Panel::Room
        {
            bar = bar.push(sharing::change_source(app, &call.video));
        }
        if let Some(call) = &app.call
            && call.video.panel == crate::video::Panel::Room
        {
            bar = bar.push(connection::toggle(app, call));
        }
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
