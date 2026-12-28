use super::*;
use crate::cache::Line;
use iced::widget::column;
use time::OffsetDateTime;

fn matches_query(query: &str, author: &str, body: &str) -> bool {
    if let Some(name) = query.strip_prefix("from:") {
        return author.to_lowercase() == name.trim();
    }
    query.is_empty() || body.to_lowercase().contains(query) || author.to_lowercase().contains(query)
}

pub(super) fn conversation(app: &App) -> View<'_> {
    let Some(channel) = app.current_channel() else {
        return container(
            column![
                mark(52., app.prefs.reduce_motion),
                heading("Your conversations", 25),
                quiet("Choose a text channel, or start a community of your own."),
                primary(
                    "Create or join a community",
                    Some(Message::Pane(Pane::Manage))
                ),
            ]
            .spacing(14)
            .align_x(Alignment::Center),
        )
        .center(Fill)
        .into();
    };
    let mut rows = column![].spacing(4).padding([12, 24]).width(Fill);
    if app.chat.before.is_some() {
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
    let today = OffsetDateTime::now_utc().to_offset(app.offset).date();
    for line in app.chat.lines.values() {
        if !matches_query(&search, &line.author, &line.body) {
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
                    row![divider(), quiet(label).size(12).font(MEDIUM), divider()]
                        .align_y(Alignment::Center)
                        .spacing(14),
                )
                .padding([9, 0]),
            );
            last_date = Some(date);
        }
        let grouped = !new_day
            && previous.is_some_and(|p| {
                p.author_id == line.author_id
                    && (0..300_000).contains(&line.unix_ms.saturating_sub(p.unix_ms))
            });
        let message = text(&line.body)
            .size(16)
            .line_height(iced::widget::text::LineHeight::Relative(1.42))
            .width(Fill);
        if grouped {
            rows = rows.push(context::area(
                row![Space::new().width(50), message],
                MenuTarget::Message(line.sequence),
            ));
        } else {
            let when = timestamp.map_or_else(String::new, |t| {
                format!("{:02}:{:02}", t.hour(), t.minute())
            });
            let own = own_id.as_deref() == Some(line.author_id.as_str());
            let mut byline = row![heading(&line.author, 15).font(BOLD)];
            if own {
                byline = byline.push(quiet("You").size(12).font(MEDIUM).style(text::primary));
            }
            let byline = byline
                .push(quiet(when).size(12))
                .spacing(10)
                .align_y(Alignment::Center);
            rows = rows.push(context::area(
                container(
                    row![
                        avatar(&line.author_id, 38.),
                        column![byline, message].spacing(3).width(Fill)
                    ]
                    .spacing(12),
                )
                .padding(iced::Padding::default().top(15.)),
                MenuTarget::Message(line.sequence),
            ));
        }
        previous = Some(line);
    }
    let username = app
        .account
        .as_ref()
        .map_or("", |a| a.profile.user.username.as_str());
    for pending in app
        .chat
        .pending
        .iter()
        .filter(|p| p.channel == channel.id && matches_query(&search, username, &p.body))
    {
        matches += 1;
        let mut actions = row![quiet(if pending.failed {
            "Send failed"
        } else {
            "Pending confirmation"
        })]
        .spacing(8)
        .align_y(Alignment::Center);
        if pending.failed {
            actions = actions
                .push(command("Retry", Message::PendingAction(pending.key, true)))
                .push(
                    command("Discard", Message::PendingAction(pending.key, false))
                        .style(paint(Tone::Danger)),
                );
        }
        rows = rows.push(
            container(column![actions, text(&pending.body).size(15)].spacing(4))
                .padding(12)
                .width(Fill)
                .style(plate),
        );
    }
    if app.chat.loading {
        rows = rows.push(quiet("Loading messages…"));
    } else if matches == 0 && !search.is_empty() {
        rows = rows.push(
            container(
                column![
                    icon(SEARCH).size(26),
                    heading("No matches", 19),
                    quiet("Try another name or phrase, or load earlier messages."),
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
    let mut content = column![].width(Fill).height(Fill);
    if let Some(value) = &app.search {
        let count = match matches {
            1 => "1 result".to_owned(),
            n => format!("{n} results"),
        };
        content = content.push(
            container(
                row![
                    field("Search loaded messages or authors", value)
                        .icon(field_icon(SEARCH))
                        .id("chat-search")
                        .on_input(Message::Search),
                    quiet(count),
                    tool(X, "Close search", Message::ToggleSearch, Tone::Quiet)
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([10, 20]),
        );
    }
    let composer = row![
        field(&format!("Message #{}", channel.name), &app.chat.compose)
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
        button(if app.online() {
            View::from(icon(ARROW_UP).size(20).width(22).height(22))
        } else {
            View::from(text("Queue").size(13))
        })
        .padding(9)
        .style(paint(Tone::Primary))
        .on_press_maybe((!app.chat.compose.trim().is_empty()).then_some(Message::Send)),
    ]
    .align_y(Alignment::Center)
    .spacing(8);
    let composer = container(composer)
        .padding([6, 8])
        .width(Fill)
        .style(|theme| {
            let c = colors(theme);
            container::Style {
                border: Border::default().color(c.line).width(1).rounded(16),
                ..surface(c.raised, 16.)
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
    content = content.push(timeline).push(
        container(composer)
            .padding(iced::Padding::new(20.).top(10.))
            .width(Fill),
    );
    if !app.people_visible() {
        return content.into();
    }
    row![
        content,
        container(Space::new())
            .width(1)
            .height(Fill)
            .style(|theme| surface(colors(theme).line, 0.)),
        people(app)
    ]
    .height(Fill)
    .into()
}

fn people(app: &App) -> View<'_> {
    let mut groups = column![].spacing(14);
    for here in [true, false] {
        let members = app
            .members
            .iter()
            .filter(|m| app.chat.online.contains(&m.user_id.to_string()) == here)
            .collect::<Vec<_>>();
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
            .padding(iced::Padding::default().top(8.)),
        );
        for member in members {
            let id = member.user_id.to_string();
            let mut identity = column![heading(&member.username, 14)]
                .width(Fill)
                .spacing(2);
            if member.role != Role::Member {
                identity = identity.push(quiet(member.role.to_string()).size(12));
            }
            let mut entry = row![avatar(&id, 34.), identity]
                .align_y(Alignment::Center)
                .spacing(10);
            if here {
                entry = entry.push(presence());
            }
            groups = groups.push(context::area(entry, MenuTarget::Member(member.user_id)));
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
        .padding(18)
        .style(|theme| surface(colors(theme).sidebar.scale_alpha(0.55), 0.))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn author_filter_excludes_mentions_and_partial_names() {
        assert!(matches_query("from:theo", "Theo", "hello"));
        assert!(!matches_query("from:theo", "Theodore", "hi Theo"));
        assert!(matches_query("theo", "Jamie", "hi Theo"));
    }
}
