use super::*;
use iced::widget::column;

pub(super) fn selector_style(theme: &iced::Theme, status: pick_list::Status) -> pick_list::Style {
    let c = colors(theme);
    let edge = if matches!(status, pick_list::Status::Active) {
        c.line
    } else {
        c.accent
    };
    pick_list::Style {
        background: c.base.into(),
        border: Border::default().rounded(9).color(edge).width(1),
        text_color: c.body,
        handle_color: c.muted,
        placeholder_color: c.muted,
    }
}

fn tab(app: &App, label: &str, pane: Pane) -> View<'static> {
    let active = pane == app.pane;
    let button = command(label, Message::Pane(pane))
        .style(paint(if active { Tone::Menu } else { Tone::Quiet }))
        .padding([9, if compact(app) { 7 } else { 13 }]);
    let line = container(Space::new())
        .width(Fill)
        .height(3)
        .style(move |theme| {
            if active {
                surface(
                    if colors(theme).base == DAY.base {
                        iced::color!(0xee845f)
                    } else {
                        NIGHT.accent
                    },
                    2.,
                )
            } else {
                container::Style::default()
            }
        });
    iced::widget::stack![
        column![button, Space::new().height(4)],
        container(line).align_bottom(Fill),
    ]
    .into()
}

fn settings_page<'a>(tabs: View<'a>, body: View<'a>) -> View<'a> {
    column![
        container(container(tabs).max_width(780).width(Fill))
            .center_x(Fill)
            .padding(iced::Padding::default().left(20.).right(20.).top(5.)),
        divider(),
        scrollable(
            container(
                container(body)
                    .padding(iced::Padding::new(20.).bottom(36.))
                    .max_width(820)
            )
            .center_x(Fill)
        )
        .id("settings-page")
        .direction(vertical_scroll())
        .height(Fill)
    ]
    .height(Fill)
    .into()
}

pub(super) fn intro(title: impl Into<String>, detail: impl Into<String>) -> View<'static> {
    column![
        heading(title, 26)
            .font(BOLD)
            .wrapping(text::Wrapping::WordOrGlyph),
        quiet(detail).size(14)
    ]
    .width(Fill)
    .spacing(5)
    .into()
}

pub(super) fn symbol(glyph: char) -> View<'static> {
    container(icon(glyph).size(20))
        .center(42)
        .style(move |theme| {
            let c = colors(theme);
            let ink = match glyph {
                VOLUME_2 | TICKET | HEADPHONES => {
                    if c.base == DAY.base {
                        iced::color!(0x7053b0)
                    } else {
                        iced::color!(0xc9b7ff)
                    }
                }
                MONITOR => c.live,
                _ => c.accent,
            };
            container::Style {
                text_color: Some(ink),
                ..surface(ink.scale_alpha(0.11), 13.)
            }
        })
        .into()
}

pub(super) fn panel(theme: &iced::Theme) -> container::Style {
    let c = colors(theme);
    container::Style {
        border: Border::default().width(1).color(c.line).rounded(14),
        ..Default::default()
    }
}

pub(super) fn expires(app: &App, timestamp: i64) -> String {
    let Ok(date) = time::OffsetDateTime::from_unix_timestamp(timestamp) else {
        return "Expiration unknown".into();
    };
    let date = date.to_offset(app.offset);
    format!(
        "Expires {} {}, {} · {:02}:{:02}",
        date.month(),
        date.day(),
        date.year(),
        date.hour(),
        date.minute()
    )
}

mod appearance;
mod audio;
mod shortcuts;

fn switch(
    title: &str,
    hint: impl Into<String>,
    enabled: bool,
    change: Option<fn(bool) -> Pref>,
) -> View<'static> {
    use iced::widget::toggler;
    let toggle = toggler(enabled)
        .size(21)
        .on_toggle_maybe(change.map(|change| move |flag| Message::Pref(change(flag))))
        .style(|theme, status| {
            let c = colors(theme);
            let mut style = toggler::default(theme, status);
            let (active, alpha) = match status {
                toggler::Status::Hovered { is_toggled } => (is_toggled, 0.87),
                toggler::Status::Active { is_toggled } => (is_toggled, 1.),
                toggler::Status::Disabled { is_toggled } => (is_toggled, 0.45),
            };
            let track = if active {
                iced::color!(0xffa16b)
            } else {
                c.muted.scale_alpha(0.45)
            };
            style.background = track.scale_alpha(alpha).into();
            style.foreground = if active { NIGHT.sidebar } else { c.base }.into();
            style
        });
    let label = button(column![heading(title, 15), quiet(hint)].spacing(4))
        .style(button::text)
        .width(Fill)
        .padding(0)
        .on_press_maybe(change.map(|set| Message::Pref(set(!enabled))));
    row![label, toggle]
        .spacing(18)
        .align_y(Alignment::Center)
        .into()
}

pub(super) fn preferences(app: &App) -> View<'_> {
    let tabs = row![
        tab(app, "Audio", Pane::Preferences),
        tab(app, "Shortcuts", Pane::Shortcuts),
        tab(app, "Appearance", Pane::Appearance),
        tab(app, "Desktop", Pane::Desktop)
    ]
    .spacing(4);
    let mut sections = match app.pane {
        Pane::Shortcuts => column![shortcuts::page(app)],
        Pane::Appearance => column![appearance::page(app)],
        Pane::Desktop => desktop(app),
        _ => column![audio::page(app)],
    }
    .spacing(20);
    if let Some(account) = &app.account {
        let mut unavailable = column![heading("Undeliverable messages", 18)].spacing(8);
        let mut any = false;
        for pending in &app.chat.pending {
            if account.catalog.channel(pending.channel).is_some() {
                continue;
            }
            any = true;
            unavailable = unavailable.push(
                row![
                    text("Channel unavailable").width(Fill),
                    command("Discard draft", Message::PendingAction(pending.key, false))
                ]
                .align_y(Alignment::Center),
            );
        }
        if any {
            sections = sections.push(section(unavailable.into()));
        }
    }
    settings_page(tabs.wrap().into(), sections.into())
}

fn desktop(app: &App) -> iced::widget::Column<'_, Message> {
    let tray = app
        .platform
        .as_ref()
        .is_some_and(crate::platform::Platform::supports_tray);
    let notifications = cfg!(windows) && tray && app.prefs.close_to_tray;
    let sections = column![
        intro("Window & notifications", "Choose what happens when you close the Relay window."),
        switch("Close to the system tray", if tray { "Stay connected until you choose Quit Relay." } else { "The system tray is unavailable on this device." }, app.prefs.close_to_tray, tray.then_some(Pref::Tray)),
        switch("Message notifications", if notifications { "Get alerts for the open channel while Relay is in the tray. Message content stays hidden." } else { "Requires closing to the system tray on Windows." },app.prefs.notifications, notifications.then_some(Pref::Notifications)),
    ].spacing(20);
    #[cfg(windows)]
    let sections = sections.push(divider()).push(appearance::overlay(app));
    #[cfg(windows)]
    let sections = {
        use crate::updates::Status;
        let status = match &app.update_status {
            Status::Disabled => return sections,
            Status::Checking => "Checking for updates…".to_owned(),
            Status::Current => "Relay is up to date.".to_owned(),
            Status::Ready(version) if app.call.is_some() => {
                format!("Relay {version} is ready. Leave the call, then quit Relay to install it.")
            }
            Status::Ready(version) => format!("Relay {version} will install when you quit."),
            Status::Unavailable => {
                "Could not check for updates. Relay will try again later.".to_owned()
            }
        };
        sections.push(section(
            column![
                heading("Updates", 18),
                text(status),
                text(concat!("Installed version ", env!("CARGO_PKG_VERSION"))).size(13)
            ]
            .spacing(8)
            .into(),
        ))
    };
    sections
}

pub(super) fn manage(app: &App) -> View<'_> {
    let Some(c) = app.selected_community() else {
        return community::add(app);
    };
    let online = app.online() && !app.remote_busy;
    let manager = c.role >= Role::Admin;
    let mut tabs = row![tab(app, "Overview", Pane::Manage)].spacing(4);
    if manager {
        tabs = tabs.push(tab(app, "Channels", Pane::Channels));
        tabs = tabs.push(tab(app, "Commands", Pane::Commands));
    }
    tabs = tabs.push(tab(app, "Members", Pane::Members));
    let mut panels = column![].spacing(20);
    if app.pane == Pane::Manage {
        if manager {
            panels = panels.push(identity::editor(
                app,
                crate::model::identity::Target::Community(c.id),
            ));
        } else {
            if let Some(key) = c.banner_id {
                panels = panels.push(
                    container(identity::banner(app, Some(key), true))
                        .width(Fill)
                        .height(154),
                );
            }
            panels = panels.push(section(
                row![
                    identity::community_icon(app, c.picture_id, 56.),
                    column![
                        heading(&c.name, 18),
                        quiet(if c.is_public {
                            "Public community"
                        } else {
                            "Private community"
                        }),
                        c.description.as_ref().map(quiet)
                    ]
                    .spacing(6)
                    .width(Fill)
                ]
                .align_y(Alignment::Center)
                .spacing(14)
                .into(),
            ));
        }
    }
    let community = c.id;
    let is_public = c.is_public;
    if app.pane == Pane::Commands && manager {
        panels = panels.push(super::slash::settings(app, community, c.role));
    }
    if c.role == Role::Owner && app.pane == Pane::Manage {
        panels = panels.push(section(column![
                heading("Visibility", 18),
                quiet("Public communities appear in Discover and any signed-in user can join. Publishing revokes unused invitation codes."),
                checkbox(is_public).label("Public community").on_toggle_maybe(online.then_some(move |value| Message::Remote(Change::CommunityVisibility(community, value)))),
            ].spacing(8).into()));
    }
    if manager && app.pane == Pane::Channels {
        panels = panels.push(community::channels(app, c));
    }
    if app.pane == Pane::Members {
        panels = panels.push(community::members(app, c));
    }
    if !manager && matches!(app.pane, Pane::Channels | Pane::Commands) {
        panels = panels.push(quiet(
            "Only administrators and the owner can manage channels and commands.",
        ));
    }
    settings_page(tabs.wrap().into(), panels.into())
}

pub(super) fn sessions(app: &App) -> View<'_> {
    let tabs = row![
        tab(app, "Profile", Pane::Profile),
        tab(app, "Connections", Pane::Connections),
        tab(app, "Devices", Pane::Sessions)
    ]
    .spacing(5);
    let body = match app.pane {
        Pane::Connections => super::federation::connected_accounts(app),
        Pane::Sessions => devices(app),
        _ => identity::editor(app, crate::model::identity::Target::Profile),
    };
    settings_page(tabs.into(), body)
}

fn devices(app: &App) -> View<'_> {
    let mut content = column![
        row![
            intro(
                "Signed-in devices",
                "Revoke any session you don’t recognize."
            ),
            button(
                row![
                    icon(REFRESH_CW).size(15),
                    text("Refresh").size(14).font(MEDIUM)
                ]
                .spacing(7)
                .align_y(Alignment::Center)
            )
            .padding([9, 12])
            .style(paint(Tone::Subtle))
            .on_press_maybe(app.online().then_some(Message::Pane(Pane::Sessions)))
        ]
        .align_y(Alignment::Center)
        .spacing(10),
    ]
    .spacing(22);
    let Some(sessions) = &app.sessions else {
        return content
            .push(quiet(if app.online() && app.error.is_none() {
                "Loading sessions…"
            } else {
                "Sessions unavailable. Reconnect and refresh."
            }))
            .into();
    };
    if let Some(session) = sessions.sessions.iter().find(|s| s.id == sessions.current) {
        content = content.push(
            container(
                row![
                    symbol(MONITOR),
                    column![
                        heading("This device", 17),
                        quiet(expires(app, session.expires_at))
                    ]
                    .spacing(4)
                    .width(Fill),
                    row![
                        icon(CHECK).size(16),
                        text("Current session").size(13).font(MEDIUM)
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center)
                ]
                .spacing(13)
                .align_y(Alignment::Center),
            )
            .padding(18)
            .width(Fill)
            .style(panel),
        );
    }
    let mut others = column![heading("Other sessions", 17)].spacing(14);
    let mut empty = true;
    for session in sessions
        .sessions
        .iter()
        .filter(|s| s.id != sessions.current)
    {
        empty = false;
        others = others.push(divider()).push(
            row![
                icon(APP_WINDOW).size(20),
                column![
                    heading(format!("Session {}", &session.id.to_string()[..8]), 15),
                    quiet(expires(app, session.expires_at))
                ]
                .spacing(4)
                .width(Fill),
                primary(
                    "Revoke",
                    (app.online() && !app.remote_busy)
                        .then_some(Message::Remote(Change::RevokeSession(session.id)))
                )
                .style(paint(Tone::Danger)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );
    }
    if empty {
        others = others.push(quiet("You’re only signed in here."));
    }
    content
        .push(others)
        .push(divider())
        .push(
            row![
                icon(LOG_OUT).size(16),
                quiet("Signing out here clears this account’s local cache and pending messages.")
                    .width(Fill)
            ]
            .align_y(Alignment::Center)
            .spacing(9),
        )
        .into()
}
