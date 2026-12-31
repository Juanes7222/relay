use super::*;
use crate::model::files::Event as FileEvent;
use crate::{cache::Line, model::ChatRow};
use iced::widget::column;
use iced::{border::Radius, color};
use time::OffsetDateTime;

fn matches_query(query: &str, author: &str, label: &str, body: &str) -> bool {
    if let Some(name) = query.strip_prefix("from:") {
        return author.to_lowercase() == name.trim();
    }
    query.is_empty()
        || body.to_lowercase().contains(query)
        || author.to_lowercase().contains(query)
        || (label != author && label.to_lowercase().contains(query))
}

fn author_color(id: &str) -> impl Fn(&iced::Theme) -> text::Style + 'static {
    // Paired with the six avatar colors in Dawn and Dusk.
    let (day, night) = [
        (color!(0x98452a), color!(0xffb689)),
        (color!(0x6946a3), color!(0xcebcff)),
        (color!(0x12695f), color!(0x8bdfd0)),
        (color!(0x963c60), color!(0xffabc8)),
        (color!(0x335d98), color!(0x9acaff)),
        (color!(0x566715), color!(0xd6e68b)),
    ][art::avatar_seed(id) % 6];
    move |theme| text::Style {
        color: Some(if colors(theme).base == DAY.base {
            day
        } else {
            night
        }),
    }
}

pub(super) fn preview(app: &App, id: &str, name: &str, face: View<'static>) -> View<'static> {
    let byline = container(
        heading(name, 14)
            .font(BOLD)
            .style(author_color(id))
            .wrapping(text::Wrapping::None),
    )
    .clip(true)
    .width(Fill);
    message_group(
        app,
        || face,
        "Hey everyone!",
        false,
        Some(byline.into()),
        false,
        None,
    )
}

fn message_group<'a>(
    app: &App,
    face: impl FnOnce() -> View<'a>,
    body: &'a str,
    own: bool,
    byline: Option<View<'a>>,
    failed: bool,
    reply: Option<&relay_protocol::v1::TextReply>,
) -> View<'a> {
    let grouped = byline.is_none();
    let mentioned = !own
        && app.account.as_ref().is_some_and(|a| {
            crate::model::activity::mentions_username(body, &a.profile.user.username)
        });
    let radius = if own {
        Radius::new(15).top_right(5)
    } else {
        Radius::new(15).top_left(5)
    };
    let bubble = container(
        text(body)
            .size(15.5)
            .line_height(text::LineHeight::Relative(1.36)),
    )
    .max_width(560)
    .padding([7, 13])
    .style(move |theme| {
        let c = colors(theme);
        let fill = if failed {
            c.danger.scale_alpha(0.09)
        } else if own || mentioned {
            c.selected
        } else if c.base == DAY.base {
            color!(0xf3f2f6)
        } else {
            color!(0x292935)
        };
        container::Style {
            background: Some(fill.into()),
            text_color: Some(c.title),
            border: Border::default().rounded(radius),
            ..Default::default()
        }
    });
    let mut group = column![].spacing(4).align_x(if own {
        Alignment::End
    } else {
        Alignment::Start
    });
    if let Some(header) = byline {
        group = group.push(container(header).padding([0, 3]));
    }
    if let Some(reply) = reply {
        group = group.push(
            container(
                command(
                    format!(
                        "{} · {}",
                        reply.author_username,
                        reply.excerpt.replace(['\n', '\t'], " ")
                    ),
                    Message::JumpToText(reply.sequence),
                )
                .width(Fill)
                .clip(true)
                .style(paint(Tone::Subtle)),
            )
            .max_width(540),
        );
    }
    let group = group.push(feedback::highlight(
        bubble.into(),
        app.motion_enabled(),
        Effect::Bubble(radius),
    ));
    // Reserve the avatar before wrapping long text, including right-aligned names.
    let inset = if own {
        iced::Padding::default().right(44.)
    } else {
        iced::Padding::default().left(44.)
    };
    let content = container(group).padding(inset);
    if grouped {
        return content.into();
    }
    let face = container(face()).width(Fill).align_x(if own {
        Alignment::End
    } else {
        Alignment::Start
    });
    iced::widget::stack![content, face].into()
}

fn message_row<'a>(
    app: &App,
    id: ChatRow,
    content: View<'a>,
    own: bool,
    grouped: bool,
) -> View<'a> {
    let entry = transition::arrival(app, id, content, own);
    container(entry)
        .width(Fill)
        .align_x(if own {
            Alignment::End
        } else {
            Alignment::Start
        })
        .padding(iced::Padding::default().top(if grouped { 0. } else { 6. }))
        .into()
}

fn attachment_controls<'a>(
    app: &App,
    line: &'a Line,
    file: &relay_protocol::v1::TextAttachment,
) -> View<'a> {
    let preview = app
        .chat
        .files
        .preview
        .as_ref()
        .filter(|(sequence, _)| *sequence == line.sequence);
    let enabled = app.online() && !app.chat.files.downloading;
    let size = if file.size >= 1024 * 1024 {
        format!("{:.1} MiB", file.size as f64 / (1024. * 1024.))
    } else {
        format!("{} KiB", file.size.div_ceil(1024))
    };
    let controls = row![
        quiet(size).size(12),
        file.image.then(|| primary(
            if preview.is_some() {
                "Hide preview"
            } else {
                "Preview"
            },
            enabled.then_some(Message::Files(FileEvent::Preview(line.sequence))),
        )
        .style(paint(Tone::Quiet))),
        primary(
            "Save file",
            enabled.then_some(Message::Files(FileEvent::Save(line.sequence)))
        )
        .style(paint(Tone::Subtle)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    column![
        preview.map(|(_, handle)| iced::widget::image(handle.clone())
            .width(Fill)
            .height(270)
            .content_fit(iced::ContentFit::Contain)),
        controls,
    ]
    .spacing(4)
    .max_width(420)
    .into()
}

pub(super) fn conversation(app: &App) -> View<'_> {
    let Some(channel) = app.current_channel() else {
        if let Some(community) = app.selected_community() {
            let channels = app
                .account
                .as_ref()
                .and_then(|a| a.catalog.channels.get(&community.id));
            if community.role >= Role::Admin && channels.is_none_or(Vec::is_empty) {
                return scrollable(container(community::first_channel(app)).padding(24))
                    .height(Fill)
                    .direction(vertical_scroll())
                    .into();
            }
            let hint = if channels.is_some_and(|list| list.iter().any(|c| c.kind == Kind::Text)) {
                "Choose a text channel in the sidebar to start chatting."
            } else if channels.is_some_and(|list| !list.is_empty()) {
                "Choose a voice room in the sidebar to join a call."
            } else {
                "Ask an administrator for access to a channel."
            };
            return container(
                column![
                    mark(44., app.prefs.reduce_motion),
                    heading(&community.name, 24)
                        .wrapping(text::Wrapping::WordOrGlyph)
                        .center(),
                    quiet(hint).size(15).center(),
                    (community.role >= Role::Admin).then(|| primary(
                        "Add text channel",
                        Some(Message::NewChannel(Kind::Text))
                    ))
                ]
                .align_x(Alignment::Center)
                .spacing(13),
            )
            .padding(24)
            .center(Fill)
            .into();
        }
        return container(
            column![
                mark(52., app.prefs.reduce_motion),
                heading("Your conversations", 25),
                quiet("Create a private space or join your friends with an invite."),
                primary(
                    "Create or join a community",
                    Some(Message::Pane(Pane::JoinCommunity))
                ),
            ]
            .spacing(14)
            .align_x(Alignment::Center),
        )
        .center(Fill)
        .into();
    };
    let mut rows = column![].spacing(4).padding([12, 20]).width(Fill);
    let remote_search = app.online() && app.search.as_ref().is_some_and(|q| !q.trim().is_empty());
    if app.chat.before.is_some() && !remote_search && app.chat.tools.context.is_none() {
        rows = rows.push(
            container(
                primary(
                    "Load older messages",
                    app.online().then_some(Message::Older),
                )
                .style(paint(Tone::Subtle)),
            )
            .center_x(Fill)
            .padding(10),
        );
    }
    let search = app.search.as_deref().unwrap_or("").trim().to_lowercase();
    let own_id = app.account.as_ref().map(|a| a.profile.user.id.to_string());
    let mut matches = 0;
    let mut previous: Option<&Line> = None;
    let mut last_date = None;
    let current = OffsetDateTime::now_utc().to_offset(app.offset);
    let today = current.date();
    for line in app.text_lines() {
        let member = app.member(&line.author_id);
        let username = member.map_or(&line.author, |m| &m.username);
        let label = member
            .and_then(|m| m.display_name.as_ref())
            .unwrap_or(username);
        if !remote_search && !matches_query(&search, username, label, &line.body) {
            continue;
        }
        matches += 1;
        let timestamp = OffsetDateTime::from_unix_timestamp(line.unix_ms.div_euclid(1000))
            .ok()
            .map(|time| time.to_offset(app.offset));
        let date = timestamp.map(|t| t.date());
        let new_day = last_date != date;
        if new_day && let Some(date) = date {
            let label = if date == today {
                "Today".into()
            } else if Some(date) == today.previous_day() {
                "Yesterday".into()
            } else {
                format!("{} {}, {}", date.month(), date.day(), date.year())
            };
            rows = rows.push(
                container(
                    row![
                        divider(),
                        container(quiet(label).size(12).font(MEDIUM))
                            .padding([3, 11])
                            .style(|theme| surface(colors(theme).raised, 12.)),
                        divider()
                    ]
                    .align_y(Alignment::Center)
                    .spacing(14),
                )
                .padding([2, 0]),
            );
            last_date = Some(date);
        }
        let grouped = !new_day
            && !remote_search
            && line.revision == 0
            && line.reply.is_none()
            && previous.is_some_and(|p| {
                p.author_id == line.author_id
                    && (0..300_000).contains(&line.unix_ms.saturating_sub(p.unix_ms))
            });
        let own = own_id.as_deref() == Some(line.author_id.as_str());
        let byline = (!grouped).then(|| {
            let when = timestamp.map_or_else(String::new, |t| {
                format!("{:02}:{:02}", t.hour(), t.minute())
            });
            let name = heading(if own { "You" } else { label }, 14).font(BOLD);
            let clock = quiet(when).size(12);
            let mut label = if own {
                row![clock, name.style(text::primary)]
            } else {
                row![name.style(author_color(&line.author_id)), clock]
            };
            if line.revision > 0 {
                label = label.push(quiet("edited").size(11));
            }
            if remote_search {
                label = label.push(
                    command("Jump to message", Message::JumpToText(line.sequence))
                        .padding([1, 4])
                        .style(paint(Tone::Link)),
                );
            }
            label.spacing(8).align_y(Alignment::Center).into()
        });
        let entry = message_group(
            app,
            || avatar(app, &line.author_id, 34.),
            &line.body,
            own,
            byline,
            false,
            line.reply.as_ref(),
        );
        let entry = quick_action(
            app.motion_enabled(),
            entry,
            MenuTarget::Message(line.sequence),
            if own {
                ActionSide::Left
            } else {
                ActionSide::Right
            },
            COPY,
            "Copy message",
            move || Message::Copy(line.body.clone()),
        );
        let entry: View<'_> = if let Some(file) = &line.attachment {
            column![entry, attachment_controls(app, line, file)]
                .align_x(if own {
                    Alignment::End
                } else {
                    Alignment::Start
                })
                .spacing(4)
                .into()
        } else {
            entry
        };
        rows = rows.push(message_row(
            app,
            ChatRow::Posted(line.sequence),
            entry,
            own,
            grouped,
        ));
        previous = Some(line);
    }
    let username = app
        .account
        .as_ref()
        .map_or("", |a| a.profile.user.username.as_str());
    let now = current.unix_timestamp() * 1000 + i64::from(current.millisecond());
    let mut continues = previous.is_some_and(|line| {
        Some(&line.author_id) == own_id.as_ref()
            && (0..300_000).contains(&now.saturating_sub(line.unix_ms))
    }) && last_date == Some(today);
    for pending in app.chat.pending.iter().filter(|p| {
        !remote_search
            && app.chat.tools.context.is_none()
            && p.channel == channel.id
            && app.chat.shows_pending(p.key)
            && matches_query(&search, username, username, &p.body)
    }) {
        matches += 1;
        let status = if pending.failed {
            "Send failed"
        } else if app.online() {
            "Sending…"
        } else {
            "Queued"
        };
        let grouped = continues && !pending.failed && app.online();
        let byline = if grouped {
            None
        } else {
            let mut header = row![].spacing(8).align_y(Alignment::Center);
            if pending.failed {
                header = header
                    .push(icon(CIRCLE_ALERT).size(14).style(text::danger))
                    .push(quiet(status).size(12).style(text::danger));
            } else {
                header = header.push(quiet(status).size(12));
            }
            Some(
                header
                    .push(heading("You", 14).font(BOLD).style(text::primary))
                    .into(),
            )
        };
        let entry = message_group(
            app,
            || avatar(app, own_id.as_deref().unwrap_or_default(), 34.),
            &pending.body,
            true,
            byline,
            pending.failed,
            None,
        );
        let entry = if grouped {
            row![quiet(status).size(12), entry]
                .align_y(Alignment::Center)
                .spacing(8)
                .into()
        } else {
            container(entry)
                .padding(iced::Padding::default().left(34.))
                .into()
        };
        rows = rows.push(message_row(
            app,
            ChatRow::Outgoing(pending.key),
            entry,
            true,
            grouped,
        ));
        continues = !pending.failed;
        if pending.failed {
            rows = rows.push(
                container(
                    row![
                        command("Retry", Message::PendingAction(pending.key, true))
                            .padding([5, 10]),
                        command("Discard", Message::PendingAction(pending.key, false))
                            .padding([5, 10])
                            .style(paint(Tone::Danger)),
                    ]
                    .spacing(6),
                )
                .align_right(Fill)
                .padding(iced::Padding::default().right(44.)),
            );
        }
    }
    if remote_search && let Some(error) = &app.chat.tools.error {
        rows = rows.push(quiet(error).style(text::danger));
    } else if remote_search && app.chat.tools.loading && matches == 0 {
        rows = rows.push(quiet("Searching channel history…"));
    } else if remote_search && !app.chat.tools.searched {
        rows = rows.push(quiet("Press Enter to search this channel’s history."));
    } else if app.chat.loading && !remote_search {
        rows = rows.push(quiet("Loading messages…"));
    } else if matches == 0 && !search.is_empty() {
        rows = rows.push(
            container(
                column![
                    icon(SEARCH).size(26),
                    heading("No matches", 19),
                    quiet("Try another name or phrase."),
                    command("Clear search", Message::Search(String::new()))
                        .style(paint(Tone::Link))
                ]
                .spacing(9)
                .align_x(Alignment::Center),
            )
            .center_x(Fill)
            .padding([32, 0]),
        );
    } else if matches == 0 {
        rows = rows.push(
            container(
                column![
                    container(icon(HASH).size(29))
                        .center(58)
                        .style(|theme| surface(colors(theme).selected, 20.)
                            .color(colors(theme).accent)),
                    heading(format!("Welcome to {}", channel.name), 24).font(BOLD),
                    quiet(if app.online() {
                        "Start the conversation with a message."
                    } else {
                        "No messages cached for this channel."
                    })
                ]
                .spacing(10),
            )
            .padding([26, 0]),
        );
    }
    if remote_search && app.chat.tools.before.is_some() {
        rows = rows.push(
            container(
                primary(
                    "More results",
                    (!app.chat.tools.loading).then_some(Message::SearchHistory(true)),
                )
                .style(paint(Tone::Subtle)),
            )
            .center_x(Fill),
        );
    }
    let mut content = column![].width(Fill).height(Fill);
    if let Some(value) = &app.search {
        let count = match matches {
            1 => "1 result".to_owned(),
            n => format!("{n} results"),
        };
        content = content.push(
            container(
                row![
                    field(
                        if app.online() {
                            "Search channel history or from:username"
                        } else {
                            "Search cached messages"
                        },
                        value
                    )
                    .icon(field_icon(SEARCH))
                    .id("chat-search")
                    .on_input(Message::Search)
                    .on_submit(Message::SearchHistory(false)),
                    app.online().then(|| primary(
                        "Search",
                        (!value.trim().is_empty() && !app.chat.tools.loading)
                            .then_some(Message::SearchHistory(false))
                    )
                    .style(paint(Tone::Subtle))),
                    quiet(count),
                    tool(app, X, "Close search", Message::ToggleSearch, Tone::Quiet)
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([10, 20]),
        );
    } else {
        // Preserve the history widget when choosing a channel from a filtered chat.
        content = content.push(column![]);
    }
    let online = app.online();
    let direct = app.is_direct_chat();
    let editing = app.chat.tools.editing.as_ref();
    let file = app.chat.files.draft.as_ref();
    let slash = file.is_none()
        && editing.is_none()
        && app.chat.tools.reply.is_none()
        && crate::model::slash::input(&app.chat.compose).is_some();
    let ready = if file.is_some() {
        online && !app.chat.files.uploading
    } else {
        !app.chat.compose.trim().is_empty()
            && editing.is_none_or(|edit| online && !edit.saving)
            && (!slash || (online && !app.slash.invoking()))
    };
    let face: View<'_> = if file.is_some() {
        container(
            text(if app.chat.files.uploading {
                "Uploading…"
            } else {
                "Send file"
            })
            .size(13)
            .font(MEDIUM),
        )
        .padding([0, 12])
        .center_y(42)
        .into()
    } else if let Some(edit) = editing {
        container(
            text(if edit.saving {
                "Saving…"
            } else {
                "Save edit"
            })
            .size(13)
            .font(MEDIUM),
        )
        .padding([0, 12])
        .center_y(42)
        .into()
    } else if online {
        art::plane(ready, app.motion_enabled())
    } else if !slash {
        container(text("Queue").size(13).font(MEDIUM))
            .padding([0, 12])
            .center_y(42)
            .into()
    } else {
        art::plane(false, app.motion_enabled())
    };
    let send = tooltip(
        button(face)
            .padding(0)
            .style(send_button)
            .on_press_maybe(ready.then_some(Message::Send)),
        text(if file.is_some() {
            "Send selected file"
        } else if editing.is_some() {
            "Save edit · Enter"
        } else if slash {
            "Run command · Enter"
        } else if online {
            "Send message · Enter"
        } else {
            "Queue for delivery · Enter"
        })
        .size(13),
        tooltip::Position::Top,
    )
    .gap(8)
    .padding(8)
    .style(plate);
    let placeholder = if direct {
        format!("Message {}", channel.name)
    } else {
        format!("Message #{}", channel.name)
    };
    let composer = row![
        tooltip(
            button(icon(PLUS).size(18))
                .padding(8)
                .style(paint(Tone::Quiet))
                .on_press_maybe(
                    (online && editing.is_none() && !app.chat.files.uploading)
                        .then_some(Message::Files(FileEvent::Pick))
                ),
            text("Attach image or file").size(13),
            tooltip::Position::Top,
        )
        .padding(8)
        .style(plate),
        field(&placeholder, &app.chat.compose)
            .id("composer")
            .on_input(Message::Compose)
            .on_submit(Message::Send)
            .width(Fill)
            .style(|theme, status| {
                let c = colors(theme);
                iced::widget::text_input::Style {
                    background: iced::Color::TRANSPARENT.into(),
                    border: if matches!(status, iced::widget::text_input::Status::Focused { .. }) {
                        Border::default()
                            .rounded(10)
                            .color(c.accent.scale_alpha(0.65))
                            .width(1)
                    } else {
                        Border::default()
                    },
                    placeholder: c.muted,
                    ..iced::widget::text_input::default(theme, status)
                }
            }),
        (editing.is_none()
            && file.is_none()
            && app.chat.tools.reply.is_none()
            && app.chat.compose.is_empty()
            && online)
            .then(|| {
                tooltip(
                    button(text("/").font(MEDIUM).size(18))
                        .padding([6, 10])
                        .style(paint(Tone::Quiet))
                        .on_press(Message::Slash(crate::model::slash::Event::Open)),
                    text("Browse commands").size(13),
                    tooltip::Position::Top,
                )
                .style(plate)
                .padding(8)
            }),
        send,
    ]
    .align_y(Alignment::Center)
    .spacing(8);
    let composer = container(composer)
        .padding([7, 8])
        .width(Fill)
        .style(|theme| {
            let c = colors(theme);
            container::Style {
                border: Border::default().color(c.line).width(1).rounded(20),
                ..surface(c.raised, 20.)
            }
        });
    let history = scrollable(rows)
        .direction(vertical_scroll())
        .id(scroll_id())
        .on_scroll(|v| Message::Scrolled(v.absolute_offset_reversed().y <= 32.))
        .height(Fill)
        .width(Fill);
    let mut timeline = iced::widget::stack![history];
    if !app.chat.follows_live && app.search.is_none() {
        timeline = timeline.push(
            container(
                button(
                    row![
                        icon(CHEVRON_DOWN).size(15),
                        text("Jump to latest").size(13).font(MEDIUM)
                    ]
                    .align_y(Alignment::Center)
                    .spacing(6),
                )
                .padding([8, 12])
                .style(paint(Tone::Primary))
                .on_press(Message::Latest),
            )
            .center_x(Fill)
            .align_bottom(Fill)
            .padding(10),
        );
    }
    let composer_notice = if let Some(file) = file {
        Some(format!("Attachment · {}", file.name))
    } else if let Some(reply) = &app.chat.tools.reply {
        Some(format!(
            "Replying to {} · {}",
            reply.author_username,
            reply.excerpt.replace(['\n', '\t'], " ")
        ))
    } else {
        editing.map(|_| "Editing message".to_owned())
    };
    let composer_notice = composer_notice.map(|label| {
        row![
            clipped_name(&label, 13),
            (editing.is_none_or(|edit| !edit.saving) && !app.chat.files.uploading).then(|| tool(
                app,
                X,
                "Cancel",
                if file.is_some() {
                    Message::Files(FileEvent::Cancel)
                } else {
                    Message::CancelComposerAction
                },
                Tone::Quiet
            )),
        ]
        .align_y(Alignment::Center)
    });
    let suggestions = (file.is_none() && editing.is_none() && app.chat.tools.reply.is_none())
        .then(|| super::slash::suggestions(app))
        .flatten();
    content = content
        .push(transition::history(app, channel.id, timeline.into()))
        .push(
            container(column![composer_notice, suggestions, composer].spacing(6))
                .padding(iced::Padding::new(20.).top(10.))
                .width(Fill),
        );
    // Keep the timeline and composer in the same tree slots when the drawer closes.
    let mut body = row![content].height(Fill);
    if !direct && (app.people_visible() || app.people_animating) {
        let panel = row![
            container(Space::new())
                .width(1)
                .height(Fill)
                .style(|theme| surface(colors(theme).line, 0.)),
            people(app)
        ]
        .height(Fill);
        body = body.push(feedback::highlight(
            panel.into(),
            app.motion_enabled(),
            Effect::Drawer {
                open: app.people_visible(),
                moving: app.people_animating,
            },
        ));
    }
    body.into()
}

#[derive(Clone, Copy)]
enum ActionSide {
    Left,
    Right,
}

fn quick_action<'a>(
    animate: bool,
    content: View<'a>,
    target: MenuTarget,
    side: ActionSide,
    glyph: char,
    hint: &'static str,
    action: impl Fn() -> Message + 'a,
) -> View<'a> {
    let member = matches!(target, MenuTarget::Member(_));
    let entry = match side {
        ActionSide::Left => container(content).padding(iced::Padding::default().left(34.)),
        ActionSide::Right if member => container(content)
            .width(Fill)
            .padding(iced::Padding::from([4, 8]).right(36.)),
        ActionSide::Right => container(content).padding(iced::Padding::default().right(34.)),
    };
    let action = tooltip(
        button(icon(glyph).size(15).width(18).height(18))
            .padding(4)
            .style(paint(Tone::Quiet))
            .on_press_with(action),
        text(hint).size(13),
        if member || matches!(side, ActionSide::Left) {
            tooltip::Position::Left
        } else {
            tooltip::Position::Right
        },
    )
    .padding(7)
    .gap(4)
    .style(plate);
    let layer = container(action).width(Fill).align_x(match side {
        ActionSide::Left => Alignment::Start,
        ActionSide::Right => Alignment::End,
    });
    let layer = if member {
        layer.center_y(Fill)
    } else {
        layer.align_bottom(Fill)
    };
    let row = iced::widget::hover(entry, layer.padding(4));
    let content = if member {
        feedback::highlight(row, animate, Effect::Row)
    } else {
        row
    };
    context::area(content, target)
}

fn people(app: &App) -> View<'_> {
    let mut groups = column![].spacing(4);
    let (present, absent): (Vec<_>, Vec<_>) = app
        .members
        .iter()
        .partition(|m| app.chat.online.contains(&m.user_id));
    for (here, members) in [(true, present), (false, absent)] {
        if members.is_empty() {
            continue;
        }
        let title = if here {
            "In this channel"
        } else {
            "Other members"
        };
        groups = groups.push(
            container(
                quiet(format!("{}  ·  {}", title.to_uppercase(), members.len()))
                    .size(11)
                    .font(BOLD),
            )
            .padding(iced::Padding::default().top(12.).left(8.).bottom(4.)),
        );
        for member in members {
            let id = member.user_id.to_string();
            let mut identity = column![heading(
                member.display_name.as_ref().unwrap_or(&member.username),
                14
            )]
            .width(Fill)
            .spacing(2);
            if member.role != Role::Member {
                identity = identity.push(quiet(member.role.to_string()).size(12));
            }
            let mut portrait = iced::widget::stack![avatar(app, &id, 34.)];
            if here {
                let dot = container(Space::new()).width(12).height(12).style(|theme| {
                    let c = colors(theme);
                    container::Style {
                        border: Border::default().rounded(6).width(2).color(c.sidebar),
                        ..surface(c.live, 6.)
                    }
                });
                portrait = portrait.push(container(dot).align_right(Fill).align_bottom(Fill));
            }
            let entry = row![portrait, identity]
                .align_y(Alignment::Center)
                .spacing(10);
            let uid = member.user_id;
            groups = groups.push(quick_action(
                app.motion_enabled(),
                entry.into(),
                MenuTarget::Member(uid),
                ActionSide::Right,
                USER_ROUND,
                "View profile",
                move || Message::Federated(crate::model::federation::Event::SeeProfile(uid)),
            ));
        }
    }
    if app.members.is_empty() {
        groups = groups.push(quiet(if app.online() {
            "Loading members…"
        } else {
            "Members unavailable offline"
        }));
    }
    container(scrollable(groups.width(Fill)).direction(vertical_scroll()))
        .width(218)
        .height(Fill)
        .padding([8, 10])
        .style(|theme| surface(colors(theme).sidebar.scale_alpha(0.55), 0.))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn author_filter_excludes_mentions_and_partial_names() {
        assert!(matches_query("from:theo", "Theo", "T", "hello"));
        assert!(!matches_query("from:theo", "Theodore", "Theo", "hi Theo"));
        assert!(matches_query("theo", "Jamie", "Jamie", "hi Theo"));
        assert!(matches_query("theo", "user42", "Theo", "hello"));
    }

    #[test]
    fn message_action_copies_only_on_click_and_preserves_right_click() {
        use iced::{
            Font, Rectangle, Renderer, Size,
            advanced::{Layout, Shell, clipboard, layout::Limits, widget::Tree},
            mouse,
        };
        let renderer = Renderer::new(Font::DEFAULT, 16.into());
        let size = Size::new(320., 60.);
        let mut entry = quick_action(
            true,
            container(text("Example")).width(Fill).height(36).into(),
            MenuTarget::Message(42),
            ActionSide::Right,
            COPY,
            "Copy message",
            || Message::Copy("Example".into()),
        );
        let widget = entry.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let node = widget.layout(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
        let mut click = |x, button| {
            let mut messages = vec![];
            let point = iced::Point::new(x, 14.);
            for event in [
                mouse::Event::CursorMoved { position: point },
                mouse::Event::ButtonPressed(button),
                mouse::Event::ButtonReleased(button),
            ] {
                widget.update(
                    &mut tree,
                    &iced::Event::Mouse(event),
                    Layout::new(&node),
                    mouse::Cursor::Available(point),
                    &renderer,
                    &mut clipboard::Null,
                    &mut Shell::new(&mut messages),
                    &Rectangle::with_size(size),
                );
            }
            messages
        };
        assert!(click(20., mouse::Button::Left).is_empty());
        assert!(
            matches!(click(305., mouse::Button::Left).as_slice(), [Message::Copy(body)] if body == "Example")
        );
        assert!(matches!(
            click(20., mouse::Button::Right).as_slice(),
            [Message::ShowMenu(MenuTarget::Message(42))]
        ));
    }
}
