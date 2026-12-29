use super::*;
use iced::widget::column;
use relay_client_sdk::control::Community;
use settings::{expires, intro, selector_style, symbol};

fn choice(glyph: char, title: &str, detail: &str, action: Message, active: bool) -> View<'static> {
    button(
        row![
            symbol(glyph),
            column![heading(title, 16), quiet(detail)]
                .spacing(4)
                .width(Fill),
            icon(if active { CHECK } else { CHEVRON_RIGHT }).size(17)
        ]
        .align_y(Alignment::Center)
        .spacing(13),
    )
    .width(Fill)
    .padding(15)
    .on_press(action)
    .style(move |theme, status| {
        let c = colors(theme);
        let hover = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(
                if active {
                    c.accent.scale_alpha(0.055)
                } else if hover {
                    c.raised
                } else {
                    c.base
                }
                .into(),
            ),
            border: Border::default()
                .rounded(14)
                .color(if active {
                    c.accent
                } else if hover {
                    c.muted
                } else {
                    c.line
                })
                .width(1),
            text_color: if active { c.accent } else { c.muted },
            ..Default::default()
        }
    })
    .into()
}

fn stage<'a>(content: View<'a>) -> View<'a> {
    container(container(content).width(Fill).max_width(530))
        .center_x(Fill)
        .into()
}

fn welcome(app: &App, title: &str, detail: &str) -> View<'static> {
    column![
        scenery::station(compact(app)),
        heading(title, 26).font(BOLD).center(),
        quiet(detail).size(15).center()
    ]
    .width(Fill)
    .align_x(Alignment::Center)
    .spacing(7)
    .into()
}

fn valid_name(value: &str) -> bool {
    let name = value.trim();
    (1..=80).contains(&name.chars().count()) && !name.chars().any(char::is_control)
}

pub(super) fn add(app: &App) -> View<'_> {
    let draft = &app.draft;
    let join = draft.use_invite;
    let busy = app.remote_busy || draft.entering.is_some();
    let enabled = app.online() && !busy;
    let mode = |label: &str, glyph, invite| {
        button(
            container(
                row![
                    icon(glyph).size(16),
                    text(label.to_owned()).size(14).font(MEDIUM)
                ]
                .align_y(Alignment::Center)
                .spacing(8),
            )
            .center_x(Fill),
        )
        .style(paint(if join == invite {
            Tone::Selected
        } else {
            Tone::Quiet
        }))
        .on_press_maybe((!busy).then_some(Message::UseInvite(invite)))
        .width(Fill)
        .padding(10)
    };
    let (label, hint, value, field_id, submit) = if join {
        (
            "Invitation code",
            "Paste the code you received",
            &draft.invitation,
            AdminField::Invite,
            (enabled && !draft.invitation.trim().is_empty())
                .then(|| Message::Remote(Change::Redeem(draft.invitation.trim().to_owned()))),
        )
    } else {
        (
            "Community name",
            "Friday night crew",
            &draft.community,
            AdminField::Community,
            (enabled && valid_name(&draft.community)).then(|| {
                Message::Remote(Change::CreateCommunity(draft.community.trim().to_owned()))
            }),
        )
    };
    let form = column![
        welcome(
            app,
            if join {
                "Join your friends"
            } else {
                "Start a community"
            },
            if join {
                "Use an invitation from someone in the community."
            } else {
                "Your community starts private. Add channels, then invite friends."
            }
        ),
        container(
            row![
                mode("Create new", PLUS, false),
                mode("Use invite", TICKET, true)
            ]
            .spacing(5)
        )
        .padding(4)
        .style(plate),
        column![
            heading(label, 14),
            field(hint, value)
                .id("community-input")
                .secure(join)
                .icon(field_icon(if join { TICKET } else { USERS }))
                .on_input_maybe(
                    (!busy).then_some(move |value| Message::AdminField(field_id, value))
                )
                .on_submit_maybe(submit.clone()),
            (!join && !value.is_empty() && !valid_name(value))
                .then(|| quiet("Enter a name between 1 and 80 characters."))
        ]
        .spacing(7),
        primary(
            if draft.entering.is_some() {
                "Opening community…"
            } else if join {
                "Join community"
            } else {
                "Create community"
            },
            submit
        )
        .width(Fill)
        .padding(13),
        command("Browse public communities", Message::Pane(Pane::Discover))
            .style(paint(Tone::Link))
    ]
    .spacing(20)
    .align_x(Alignment::Center);
    scrollable(container(stage(form.into())).padding(24))
        .direction(vertical_scroll())
        .height(Fill)
        .id("settings-page")
        .into()
}

pub(super) fn first_channel(app: &App) -> View<'static> {
    stage(
        column![
            welcome(
                app,
                "Create your first channel",
                "Choose how you want to talk. You can add more channels later."
            ),
            Space::new().height(4),
            choice(
                HASH,
                "Text channel",
                "Share messages and catch up at any time.",
                Message::NewChannel(Kind::Text),
                false
            ),
            choice(
                VOLUME_2,
                "Voice room",
                "Talk live, turn on video or share your screen.",
                Message::NewChannel(Kind::Voice),
                false
            )
        ]
        .spacing(12)
        .into(),
    )
}

pub(super) fn channels<'a>(app: &'a App, community: &Community) -> View<'a> {
    if app.draft.creating_channel || app.draft.editing.is_some() {
        return channel_form(app, community.role);
    }
    let channels = app
        .account
        .as_ref()
        .and_then(|a| a.catalog.channels.get(&community.id));
    let Some(channels) = channels.filter(|list| !list.is_empty()) else {
        return first_channel(app);
    };
    let mut list = column![
        row![
            intro("Channels", "Manage where people talk and who has access."),
            primary("New channel", Some(Message::NewChannel(Kind::Text)))
        ]
        .align_y(Alignment::Center)
        .spacing(10)
    ]
    .spacing(15);
    for channel in channels {
        let voice = channel.kind == Kind::Voice;
        let access = match channel.minimum_role {
            Role::Member => "All members",
            Role::Admin => "Administrators and owner",
            Role::Owner => "Owner only",
        };
        list = list.push(divider()).push(
            row![
                symbol(if voice { VOLUME_2 } else { HASH }),
                column![
                    heading(&channel.name, 16).wrapping(text::Wrapping::WordOrGlyph),
                    quiet(format!(
                        "{} · {access}",
                        if voice { "Voice room" } else { "Text channel" }
                    ))
                ]
                .width(Fill)
                .spacing(4),
                command("Edit", Message::EditChannel(channel.id)).style(paint(Tone::Menu)),
                tooltip(
                    button(icon(TRASH).size(16).width(32).height(32))
                        .padding(0)
                        .style(paint(Tone::Quiet))
                        .on_press_maybe((app.online() && !app.remote_busy).then_some(
                            Message::Remote(Change::DeleteChannel(community.id, channel.id))
                        )),
                    text("Delete channel").size(13),
                    tooltip::Position::FollowCursor
                )
                .style(plate)
                .padding(8)
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        );
    }
    list.into()
}

fn channel_form(app: &App, role: Role) -> View<'_> {
    let draft = &app.draft;
    let editing = draft.editing.is_some();
    let voice = draft.kind == Kind::Voice;
    let valid = valid_name(&draft.channel);
    let submit = (app.online() && !app.remote_busy && valid && role >= draft.minimum)
        .then_some(Message::SubmitChannel);
    let mut form = column![intro(
        if editing {
            if voice {
                "Edit voice room"
            } else {
                "Edit text channel"
            }
        } else {
            "New channel"
        },
        if editing {
            "Change the name or limit who can access this channel."
        } else {
            "Choose a type, give it a name and set access."
        }
    )]
    .spacing(17);
    if !editing {
        let text = choice(
            HASH,
            "Text channel",
            "Messages and history",
            Message::ChannelKind(Kind::Text),
            !voice,
        );
        let room = choice(
            VOLUME_2,
            "Voice room",
            "Live calls and video",
            Message::ChannelKind(Kind::Voice),
            voice,
        );
        form = if compact(app) {
            form.push(column![text, room].spacing(8))
        } else {
            form.push(row![text, room].spacing(12))
        };
    }
    let roles: Vec<_> = [Role::Member, Role::Admin, Role::Owner]
        .into_iter()
        .filter(|r| *r <= role)
        .collect();
    form.push(
        column![
            heading(if voice { "Room name" } else { "Channel name" }, 14),
            field(if voice { "Game night" } else { "general" }, &draft.channel)
                .id("channel-name")
                .icon(field_icon(if voice { VOLUME_2 } else { HASH }))
                .on_input_maybe(
                    (!app.remote_busy)
                        .then_some(|value| Message::AdminField(AdminField::Channel, value))
                )
                .on_submit_maybe(submit.clone()),
            (!draft.channel.is_empty() && !valid).then(|| quiet("Use 1 to 80 characters."))
        ]
        .spacing(7),
    )
    .push(
        column![
            heading("Minimum role", 14),
            pick_list(roles, Some(draft.minimum), Message::ChannelRole)
                .style(selector_style)
                .text_size(15)
                .padding(11)
                .width(Fill),
            quiet(match draft.minimum {
                Role::Member => "Everyone in the community has access.",
                Role::Admin => "Only administrators and the owner have access.",
                Role::Owner => "Only you have access.",
            })
        ]
        .spacing(7),
    )
    .push(divider())
    .push(
        row![
            Space::new().width(Fill),
            primary("Cancel", (!app.remote_busy).then_some(Message::CancelEdit))
                .style(paint(Tone::Quiet)),
            primary(
                if app.remote_busy {
                    "Saving…"
                } else if editing {
                    "Save changes"
                } else if voice {
                    "Create room"
                } else {
                    "Create channel"
                },
                submit
            )
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .into()
}

pub(super) fn members<'a>(app: &'a App, community: &Community) -> View<'a> {
    let manager = community.role >= Role::Admin;
    let can_invite = manager && !community.is_public;
    let ready = app.online() && !app.remote_busy;
    let id = community.id;
    let solo = app.members.len() == 1;
    let detail = if community.is_public {
        "Anyone on this server can join through Discover."
    } else if can_invite && solo {
        "You’re the first person here."
    } else if manager {
        "Manage access and invite people to this private community."
    } else {
        "Ask an administrator for a private invitation."
    };
    let create = || {
        primary(
            if app.remote_busy {
                "Please wait…"
            } else {
                "Create invite"
            },
            ready.then_some(Message::Remote(Change::IssueInvitation(id))),
        )
    };
    let mut body = column![
        row![intro("Members", detail), (can_invite && !solo).then(create)]
            .align_y(Alignment::Center)
            .spacing(12)
    ]
    .spacing(18);
    if can_invite && (solo || app.issued.is_some()) {
        let (title, hint, action) = if let Some(invite) = &app.issued {
            (
                "Invitation ready",
                "Share the code privately. Only one person can use it.",
                command(
                    if invite.copied {
                        "Copy again"
                    } else {
                        "Copy code"
                    },
                    Message::CopyInvite,
                )
                .style(paint(Tone::Primary)),
            )
        } else {
            (
                "Invite a friend",
                "Create a single-use code, then send it to a friend. It expires in 24 hours.",
                create(),
            )
        };
        let details = column![heading(title, 17), quiet(hint).size(14)]
            .width(Fill)
            .spacing(4);
        let ticket: View = if compact(app) {
            column![details, action].spacing(10).into()
        } else {
            row![symbol(TICKET), details, action]
                .align_y(Alignment::Center)
                .spacing(16)
                .into()
        };
        body = body.push(container(ticket).width(Fill).padding(20).style(|theme| {
            let c = colors(theme);
            container::Style {
                background: Some(
                    if c.base == DAY.base {
                        iced::color!(0xf4f1fa)
                    } else {
                        iced::color!(0x2d283e)
                    }
                    .into(),
                ),
                border: Border::default().rounded(14),
                ..Default::default()
            }
        }));
        if solo && app.issued.is_some() {
            body = body.push(create().style(paint(Tone::Link)));
        }
    }
    if app.members.is_empty() {
        body = body.push(quiet("Member directory unavailable."));
    }
    for member in &app.members {
        let own = app
            .account
            .as_ref()
            .is_some_and(|account| account.profile.user.id == member.user_id);
        let name = member.display_name.as_ref().unwrap_or(&member.username);
        let mut line = row![
            avatar(app, &member.user_id.to_string(), 40.),
            column![
                heading(
                    if own {
                        format!("{name} (you)")
                    } else {
                        name.clone()
                    },
                    16
                )
                .wrapping(text::Wrapping::WordOrGlyph),
                quiet(if member.display_name.is_some() {
                    format!("@{} · {}", member.username, member.role)
                } else {
                    member.role.to_string()
                })
                .wrapping(text::Wrapping::WordOrGlyph)
            ]
            .spacing(4)
            .width(Fill)
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        body = body.push(divider());
        if manager && community.role > member.role {
            let mut controls = row![].spacing(8).align_y(Alignment::Center);
            if community.role == Role::Owner {
                let next = if member.role == Role::Member {
                    Role::Admin
                } else {
                    Role::Member
                };
                controls = controls.push(
                    primary(
                        format!("Make {next}"),
                        ready.then_some(Message::Remote(Change::Role(id, member.user_id, next))),
                    )
                    .style(paint(Tone::Subtle)),
                );
            }
            controls = controls.push(
                primary(
                    "Remove",
                    ready.then_some(Message::Remote(Change::RemoveMember(id, member.user_id))),
                )
                .style(paint(Tone::Danger)),
            );
            if compact(app) {
                body = body.push(column![line, controls].spacing(9));
                continue;
            }
            line = line.push(controls);
        }
        body = body.push(line);
    }
    if can_invite && !app.invitations.is_empty() {
        body = body
            .push(Space::new().height(6))
            .push(heading("Invitations", 18));
        for invite in &app.invitations {
            let active = invite.status == "active";
            let label = if active {
                expires(app, invite.expires_at)
            } else {
                invite.status.clone()
            };
            body = body.push(divider()).push(
                row![
                    icon(TICKET).size(18),
                    column![
                        heading(format!("Invite {}", &invite.id.to_string()[..8]), 14),
                        quiet(label)
                    ]
                    .spacing(4)
                    .width(Fill),
                    active.then(|| primary(
                        "Revoke",
                        ready.then_some(Message::Remote(Change::RevokeInvitation(id, invite.id)))
                    )
                    .style(paint(Tone::Danger)))
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            );
        }
    }
    body.into()
}
