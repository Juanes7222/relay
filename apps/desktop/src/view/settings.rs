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
    let tone = if pane == app.pane {
        Tone::Selected
    } else {
        Tone::Quiet
    };
    control(
        app,
        command(label, Message::Pane(pane)).padding([8, 11]),
        tone,
        Effect::Control,
    )
}

fn settings_page<'a>(tabs: View<'a>, body: View<'a>) -> View<'a> {
    column![
        container(container(tabs).max_width(780).width(Fill))
            .center_x(Fill)
            .padding([12, 20]),
        scrollable(
            container(
                container(body)
                    .padding(iced::Padding::new(20.).top(0.))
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

fn theme_choice(app: &App, dark: bool) -> View<'static> {
    let active = dark == app.prefs.dark;
    let palette = if dark { NIGHT } else { DAY };
    let mut label = row![heading(if dark { "Dusk" } else { "Dawn" }, 15).width(Fill)]
        .align_y(Alignment::Center);
    if active {
        label = label.push(icon(CHECK).size(16));
    }
    let swatch = |width: u32, color| {
        container(Space::new())
            .height(6)
            .width(width)
            .style(move |_| surface(color, 3.))
    };
    let sample = row![
        container(
            column![
                swatch(28, palette.muted),
                swatch(32, palette.accent),
                swatch(20, palette.muted)
            ]
            .spacing(7)
        )
        .padding(10)
        .height(64)
        .style(move |_| surface(palette.sidebar, 6.)),
        container(
            column![
                swatch(36, palette.title),
                swatch(48, palette.muted),
                swatch(28, palette.muted)
            ]
            .spacing(7)
        )
        .padding(10)
    ]
    .align_y(Alignment::Center);
    control(
        app,
        button(
            column![
                container(sample)
                    .style(move |_| surface(palette.base, 6.))
                    .width(Fill),
                label
            ]
            .spacing(8),
        )
        .padding(10)
        .width(Fill)
        .on_press(Message::Pref(Pref::Dark(dark))),
        if active { Tone::Selected } else { Tone::Subtle },
        Effect::Control,
    )
}

pub(super) fn preferences(app: &App) -> View<'_> {
    let tabs = row![
        tab(app, "Audio & shortcuts", Pane::Preferences),
        tab(app, "Appearance & window", Pane::Appearance)
    ]
    .spacing(6);
    let mut sections = if app.pane == Pane::Appearance {
        appearance(app)
    } else {
        audio_settings(app)
    };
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
    settings_page(tabs.into(), sections.into())
}

fn audio_settings(app: &App) -> iced::widget::Column<'_, Message> {
    let mut inputs = vec!["System microphone".to_owned(), "Off".to_owned()];
    let mut outputs = vec![
        "Current system output".to_owned(),
        "Follow system output".to_owned(),
        "Off".to_owned(),
    ];
    for device in &app.devices {
        if device.input {
            inputs.push(device_label(device));
        }
        if device.output {
            outputs.push(device_label(device));
        }
    }
    let audio = column![
        row![icon(HEADPHONES), heading("Audio devices", 18)]
            .spacing(10)
            .align_y(Alignment::Center),
        text("Microphone").size(13),
        pick_list(inputs, Some(app.prefs.input.clone()), |id| Message::Pref(
            Pref::Input(id)
        ))
        .style(selector_style)
        .padding(10)
        .text_size(15)
        .width(Fill),
        text("Playback output").size(13),
        pick_list(outputs, Some(app.prefs.output.clone()), |id| Message::Pref(
            Pref::Output(id)
        ))
        .style(selector_style)
        .padding(10)
        .text_size(15)
        .width(Fill),
        command("Refresh devices", Message::RefreshDevices),
        checkbox(app.prefs.noise)
            .label("Noise suppression")
            .on_toggle(|value| Message::Pref(Pref::Noise(value))),
        checkbox(app.prefs.echo)
            .label("Echo cancellation")
            .on_toggle(|value| Message::Pref(Pref::Echo(value))),
    ]
    .spacing(10);
    let shortcut = column![
        row![icon(KEYBOARD), heading("Push-to-talk", 18)]
            .spacing(10)
            .align_y(Alignment::Center),
        checkbox(app.prefs.push_to_talk)
            .label("Require the shortcut to speak")
            .on_toggle(|value| Message::Pref(Pref::PushToTalk(value))),
        row![
            field("Shortcut, for example F8", &app.shortcut)
                .on_input(|value| Message::AdminField(AdminField::Shortcut, value))
                .padding(9),
            command("Apply shortcut", Message::Pref(Pref::Shortcut)),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(11);
    column![
        section(audio.into()),
        voice_shortcuts(app),
        section(shortcut.into())
    ]
    .spacing(14)
}

fn voice_shortcuts(app: &App) -> View<'_> {
    use crate::{model::voice_shortcuts::Edit, voice_shortcuts::Action};

    let editor = &app.voice_shortcut_editor;
    let binding = app.prefs.voice_shortcuts.get(editor.action);
    let edit = Message::EditVoiceShortcut;
    let mut settings = column![
        row![icon(KEYBOARD), heading("Call shortcuts", 18)]
            .spacing(10)
            .align_y(Alignment::Center),
        pick_list(Action::ALL, Some(editor.action), move |action| edit(
            Edit::Select(action)
        ))
        .style(selector_style)
        .padding(9)
        .width(Fill),
        row![
            field("Shortcut, for example Ctrl+M", &editor.draft.shortcut)
                .on_input(move |shortcut| edit(Edit::Shortcut(shortcut)))
                .on_submit(edit(Edit::Apply))
                .padding(9)
                .width(Fill),
            command(
                if editor.recording {
                    "Cancel recording"
                } else {
                    "Record"
                },
                edit(Edit::Record)
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(10);
    if editor.recording {
        settings = settings.push(quiet("Press a shortcut now, or press Esc to cancel."));
    }
    if cfg!(windows) {
        settings = settings.push(
            checkbox(editor.draft.global)
                .label("Work when Relay is in the background")
                .on_toggle(move |enabled| edit(Edit::Global(enabled))),
        );
    }
    if let Some(error) = editor.error {
        settings = settings.push(text(error).size(13).style(text::danger));
    } else if binding.global
        && !binding.shortcut.is_empty()
        && !app.global_voice_shortcut(editor.action)
    {
        settings = settings.push(quiet(
            "Global shortcut unavailable. This shortcut works when Relay is focused.",
        ));
    }
    settings = settings.push(
        row![
            command("Clear", edit(Edit::Clear)).style(paint(Tone::Quiet)),
            command("Restore default", edit(Edit::Reset)).style(paint(Tone::Quiet)),
            Space::new().width(Fill),
            primary(
                "Apply shortcut",
                (!editor.recording).then_some(edit(Edit::Apply))
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    );
    section(settings.into())
}

fn appearance(app: &App) -> iced::widget::Column<'_, Message> {
    let appearance = column![
        row![icon(PALETTE), heading("Appearance", 18)]
            .spacing(10)
            .align_y(Alignment::Center),
        row![theme_choice(app, false), theme_choice(app, true)].spacing(10),
        text(format!("Interface scale {}%", app.prefs.scale)).size(13),
        slider(85..=135, app.prefs.scale, |value| Message::Pref(
            Pref::Scale(value)
        ))
        .step(5u16),
        checkbox(app.prefs.reduce_motion)
            .label("Reduce motion")
            .on_toggle(|value| Message::Pref(Pref::ReduceMotion(value))),
    ]
    .spacing(14);
    let desktop = column![
        row![icon(MONITOR), heading("Window & notifications", 18)]
            .spacing(10)
            .align_y(Alignment::Center),
        checkbox(app.prefs.close_to_tray)
            .label("Close to the system tray")
            .on_toggle_maybe(
                app.platform
                    .as_ref()
                    .is_some_and(crate::platform::Platform::supports_tray)
                    .then_some(|value| Message::Pref(Pref::Tray(value))),
            ),
        checkbox(app.prefs.notifications)
            .label("Notify about new messages while in the tray")
            .on_toggle_maybe(
                cfg!(windows).then_some(|value| Message::Pref(Pref::Notifications(value))),
            ),
    ]
    .spacing(11);
    let sections = column![section(appearance.into()), section(desktop.into())].spacing(14);
    #[cfg(windows)]
    let sections = sections.push(game_overlay(app));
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

#[cfg(windows)]
fn game_overlay(app: &App) -> View<'_> {
    let preferences = &app.prefs.overlay;
    let mut controls = column![
        row![icon(MONITOR), heading("Game overlay", 18)]
            .spacing(10)
            .align_y(Alignment::Center),
        checkbox(preferences.enabled)
            .label("Show participants over games")
            .on_toggle(|enabled| Message::Pref(Pref::OverlayEnabled(enabled))),
        quiet("Available in windowed and borderless games. Follows the active monitor.").size(13),
    ]
    .spacing(11);
    if preferences.enabled {
        controls = controls
            .push(text("Screen corner").size(13))
            .push(
                pick_list(
                    crate::overlay::Corner::ALL,
                    Some(preferences.corner),
                    |corner| Message::Pref(Pref::OverlayCorner(corner)),
                )
                .style(selector_style)
                .padding(9)
                .text_size(15),
            )
            .push(
                checkbox(preferences.cameras)
                    .label("Show participant cameras")
                    .on_toggle(|enabled| Message::Pref(Pref::OverlayCameras(enabled))),
            );
    }
    section(controls.into())
}

pub(super) fn manage(app: &App) -> View<'_> {
    let online = app.online();
    let role = app.community_role();
    let manager = role.is_some_and(|role| role >= Role::Admin);
    let mut tabs = row![].spacing(5);
    if app.community.is_some() {
        tabs = tabs.push(tab(app, "Overview", Pane::Manage));
    }
    if manager {
        tabs = tabs.push(tab(app, "Channels", Pane::Channels));
        tabs = tabs.push(tab(app, "Commands", Pane::Commands));
    }
    if app.community.is_some() {
        tabs = tabs.push(tab(app, "Members", Pane::Members));
    }
    tabs = tabs.push(tab(app, "Create or join", Pane::JoinCommunity));
    let mut panels = column![].spacing(14);
    if app.pane == Pane::Manage
        && let Some(c) = app.selected_community()
    {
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
    if app.pane == Pane::JoinCommunity
        || app.community.is_none()
        || (matches!(app.pane, Pane::Channels | Pane::Commands) && !manager)
    {
        panels = panels.push(section(
            column![
                heading("Create or join a community", 18),
                row![
                    field("Community name", &app.draft.community)
                        .on_input(|value| Message::AdminField(AdminField::Community, value))
                        .padding(9),
                    primary(
                        "Create community",
                        (online && !app.draft.community.trim().is_empty()).then(
                            || Message::Remote(Change::CreateCommunity(
                                app.draft.community.clone()
                            ))
                        )
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    field("Invitation code", &app.draft.invitation)
                        .secure(true)
                        .on_input(|value| Message::AdminField(AdminField::Invite, value))
                        .padding(9),
                    primary(
                        "Join community",
                        (online && !app.draft.invitation.trim().is_empty())
                            .then(|| Message::Remote(Change::Redeem(app.draft.invitation.clone())))
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(10)
            .into(),
        ));
    }
    if let Some(community) = app.community {
        if manager && app.pane == Pane::Commands {
            panels = panels.push(super::slash::settings(
                app,
                community,
                role.unwrap_or(Role::Member),
            ));
        }
        let is_public = app
            .selected_community()
            .is_some_and(|entry| entry.is_public);
        if role == Some(Role::Owner) && app.pane == Pane::Manage {
            panels = panels.push(section(column![
                heading("Visibility", 18),
                quiet("Public communities appear in Discover and any signed-in user can join. Publishing revokes unused invitation codes."),
                checkbox(is_public).label("Public community").on_toggle_maybe(online.then_some(move |value| Message::Remote(Change::CommunityVisibility(community, value)))),
            ].spacing(8).into()));
        }
        if manager && app.pane == Pane::Channels {
            let mut channels = column![heading("Channels", 18)].spacing(9);
            if let Some(list) = app
                .account
                .as_ref()
                .and_then(|account| account.catalog.channels.get(&community))
            {
                for channel in list {
                    channels = channels.push(
                        row![
                            icon(if channel.kind == Kind::Voice {
                                VOLUME_2
                            } else {
                                HASH
                            }),
                            column![
                                heading(&channel.name, 15),
                                quiet(format!(
                                    "{} · {} access",
                                    channel.kind, channel.minimum_role
                                ))
                            ]
                            .spacing(2)
                            .width(Fill),
                            tool(
                                app,
                                PENCIL,
                                "Edit channel",
                                Message::EditChannel(channel.id),
                                Tone::Quiet
                            ),
                            tooltip(
                                button(icon(TRASH).width(20).height(20))
                                    .padding(7)
                                    .style(paint(Tone::Danger))
                                    .on_press_maybe(online.then_some(Message::Remote(
                                        Change::DeleteChannel(community, channel.id)
                                    ))),
                                text("Delete channel").size(13),
                                tooltip::Position::FollowCursor
                            )
                            .gap(9)
                            .padding(8)
                            .style(plate),
                        ]
                        .spacing(7)
                        .align_y(Alignment::Center),
                    );
                }
            }
            let mut editor = row![
                heading(
                    if app.draft.editing.is_some() {
                        "Edit channel"
                    } else {
                        "New channel"
                    },
                    18
                )
                .width(Fill)
            ]
            .align_y(Alignment::Center);
            if app.draft.editing.is_some() {
                editor =
                    editor.push(command("Cancel", Message::CancelEdit).style(paint(Tone::Quiet)));
            }
            let editor = column![
                editor,
                field("Channel name", &app.draft.channel)
                    .id("channel-name")
                    .on_input(|value| Message::AdminField(AdminField::Channel, value))
                    .padding(9),
                row![
                    pick_list(
                        [Kind::Text, Kind::Voice],
                        Some(app.draft.kind),
                        Message::ChannelKind
                    )
                    .style(selector_style)
                    .padding(9)
                    .text_size(14),
                    pick_list(
                        [Role::Member, Role::Admin, Role::Owner],
                        Some(app.draft.minimum),
                        Message::ChannelRole
                    )
                    .style(selector_style)
                    .padding(9)
                    .text_size(14),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                primary(
                    if app.draft.editing.is_some() {
                        "Save channel"
                    } else {
                        "Create channel"
                    },
                    (online && !app.draft.channel.trim().is_empty())
                        .then_some(Message::SubmitChannel)
                ),
            ]
            .spacing(10);
            panels = panels
                .push(section(editor.into()))
                .push(section(channels.into()));
        }
        if app.pane == Pane::Members {
            let mut members = column![heading("Members", 18)].spacing(7);
            if app.members.is_empty() {
                members = members.push(text("Member directory is unavailable.").size(13));
            }
            for member in &app.members {
                let mut actions = row![
                    avatar(app, &member.user_id.to_string(), 32.),
                    column![
                        heading(&member.username, 15),
                        quiet(member.role.to_string())
                    ]
                    .width(Fill)
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                if online && role == Some(Role::Owner) && member.role != Role::Owner {
                    let next = if member.role == Role::Member {
                        Role::Admin
                    } else {
                        Role::Member
                    };
                    actions = actions.push(command(
                        format!("Make {next}"),
                        Message::Remote(Change::Role(community, member.user_id, next)),
                    ));
                }
                if online && manager && role.is_some_and(|role| role > member.role) {
                    actions = actions.push(
                        command(
                            "Remove",
                            Message::Remote(Change::RemoveMember(community, member.user_id)),
                        )
                        .style(paint(Tone::Danger)),
                    );
                }
                members = members.push(actions);
            }
            if manager && !is_public {
                let mut invites = column![
                    heading("Invitations", 18),
                    primary(
                        "Create invitation",
                        online.then_some(Message::Remote(Change::IssueInvitation(community)))
                    ),
                ]
                .spacing(9);
                if let Some(token) = &app.issued {
                    invites = invites.push(
                        row![
                            text("Invitation ready").size(13),
                            command("Copy code", Message::Copy(token.clone()))
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    );
                }
                for invite in &app.invitations {
                    let mut line = row![
                        text(format!(
                            "{} · {}",
                            &invite.id.to_string()[..8],
                            invite.status
                        ))
                        .width(Fill)
                    ]
                    .spacing(8);
                    if online && invite.status == "active" {
                        line = line.push(command(
                            "Revoke",
                            Message::Remote(Change::RevokeInvitation(community, invite.id)),
                        ));
                    }
                    invites = invites.push(line);
                }
                panels = panels.push(section(invites.into()));
            }
            panels = panels.push(section(members.into()));
        }
    }
    settings_page(tabs.into(), panels.into())
}

pub(super) fn sessions(app: &App) -> View<'_> {
    let tabs = row![
        tab(app, "Profile", Pane::Profile),
        tab(app, "Connections", Pane::Connections),
        tab(app, "Devices", Pane::Sessions)
    ]
    .spacing(5);
    let body = match app.pane {
        Pane::Connections => section(super::federation::connected_accounts(app)),
        Pane::Sessions => devices(app),
        _ => identity::editor(app, crate::model::identity::Target::Profile),
    };
    settings_page(tabs.into(), body)
}

fn devices(app: &App) -> View<'_> {
    let mut content = column![
        heading("Signed-in devices", 18),
        quiet("Sign out to clear this account’s cache and pending messages."),
        command("Refresh sessions", Message::Pane(Pane::Sessions))
    ]
    .spacing(12);
    if let Some(sessions) = &app.sessions {
        for session in &sessions.sessions {
            let current = session.id == sessions.current;
            let label = if current {
                "This session".into()
            } else {
                format!("Session {}", &session.id.to_string()[..8])
            };
            let mut line = row![icon(MONITOR), text(label).width(Fill)]
                .spacing(12)
                .align_y(Alignment::Center);
            if !current {
                line = line.push(
                    primary(
                        "Revoke",
                        app.online()
                            .then_some(Message::Remote(Change::RevokeSession(session.id))),
                    )
                    .style(paint(Tone::Danger)),
                );
            } else {
                line = line.push(icon(CHECK).style(text::success));
            }
            content = content.push(line);
        }
    } else {
        content = content.push(text("Session list is unavailable.").size(13));
    }
    section(content.into())
}
