use super::*;
use crate::model::slash::{Event, Load, input};
use iced::widget::column;
use relay_protocol::control::SlashArgument;
use uuid::Uuid;

pub(super) fn suggestions(app: &App) -> Option<View<'_>> {
    let (name, argument) = input(&app.chat.compose)?;
    let name = name.to_ascii_lowercase();
    let panel = if !app.online() {
        column![quiet(
            "Connect to run commands. Start with // to send a literal slash."
        )]
    } else if app.slash.invoking() {
        column![quiet("Running command…")]
    } else {
        match &app.slash.catalog {
            Load::Idle | Load::Loading => column![quiet("Loading commands…")],
            Load::Failed(reason) => column![
                quiet(reason),
                action("Reload commands", Event::ReloadCatalog)
            ],
            Load::Ready(entries) => {
                let visible: Vec<_> = entries
                    .iter()
                    .filter(|entry| {
                        if argument.is_some() {
                            entry.name == name
                        } else {
                            entry.name.starts_with(&name)
                        }
                    })
                    .collect();
                if visible.is_empty() {
                    column![
                        quiet("No matching commands. Start with // to send a literal slash."),
                        action("Reload commands", Event::ReloadCatalog)
                    ]
                } else {
                    let mut choices = column![].spacing(2).width(Fill);
                    for entry in visible {
                        let hint = match entry.argument {
                            SlashArgument::None => "",
                            SlashArgument::Text => " <text>",
                            SlashArgument::Sides => " [sides]",
                        };
                        let label = column![
                            heading(format!("/{}{hint}", entry.name), 14),
                            quiet(&entry.description),
                        ]
                        .spacing(2)
                        .width(Fill);
                        choices = if argument.is_some() {
                            choices.push(container(label).padding([5, 8]))
                        } else {
                            choices.push(
                                button(label)
                                    .padding([5, 8])
                                    .width(Fill)
                                    .style(paint(Tone::Quiet))
                                    .on_press(Message::Slash(Event::Choose(entry.name.clone()))),
                            )
                        };
                    }
                    column![
                        scrollable(choices)
                            .direction(vertical_scroll())
                            .height(Length::Shrink)
                            .width(Fill)
                    ]
                }
            }
        }
    };
    Some(
        container(panel.spacing(6).width(Fill))
            .padding(8)
            .max_height(220)
            .width(Fill)
            .style(plate)
            .into(),
    )
}

fn action(label: &str, event: Event) -> button::Button<'static, Message> {
    command(label, Message::Slash(event)).style(paint(Tone::Quiet))
}

#[derive(Clone, PartialEq)]
struct ChannelChoice {
    id: Option<Uuid>,
    name: String,
}

impl std::fmt::Display for ChannelChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

pub(super) fn settings(app: &App, community: Uuid, role: Role) -> View<'_> {
    let can_edit = app.online() && !app.slash.busy;
    let refresh = tooltip(
        button(icon(REFRESH_CW).size(16).width(34).height(34))
            .padding(0)
            .style(paint(Tone::Quiet))
            .on_press_maybe(can_edit.then_some(Message::Slash(Event::ReloadSettings))),
        text("Refresh commands").size(13),
        tooltip::Position::FollowCursor,
    )
    .padding(7)
    .style(plate);
    let mut listing = column![
        row![
            settings::intro(
                "Slash commands",
                "Type / in a text channel to see available commands."
            ),
            refresh,
            primary(
                "New command",
                (can_edit && matches!(app.slash.settings, Load::Ready(_)))
                    .then_some(Message::Slash(Event::New))
            )
        ]
        .align_y(Alignment::Center)
        .spacing(10)
    ]
    .spacing(15);
    let entries = match &app.slash.settings {
        Load::Idle | Load::Loading => {
            let status = if app.online() {
                "Loading commands…"
            } else {
                "Connect to manage commands."
            };
            return listing.push(quiet(status)).into();
        }
        Load::Failed(reason) => return listing.push(quiet(reason)).into(),
        Load::Ready(entries) => entries,
    };
    let mut channels = vec![ChannelChoice {
        id: None,
        name: "All text channels".into(),
    }];
    if let Some(list) = app
        .account
        .as_ref()
        .and_then(|account| account.catalog.channels.get(&community))
    {
        channels.extend(
            list.iter()
                .filter(|channel| channel.kind == Kind::Text)
                .map(|channel| ChannelChoice {
                    id: Some(channel.id),
                    name: format!("#{}", channel.name),
                }),
        );
    }
    let channel_choice = |id| {
        channels
            .iter()
            .find(|channel| channel.id == id)
            .cloned()
            .unwrap_or_else(|| ChannelChoice {
                id,
                name: "Unavailable channel".into(),
            })
    };
    let editor = &app.slash.editor;
    if !editor.editing && !app.slash.creating {
        for entry in entries {
            let scope = channel_choice(entry.settings.channel_id);
            let mut actions = row![
                primary(
                    "Edit",
                    can_edit.then(|| Message::Slash(Event::Edit(Some(entry.name.clone()))))
                )
                .style(paint(Tone::Subtle))
            ]
            .align_y(Alignment::Center)
            .spacing(8);
            if app.slash.confirming.as_ref() == Some(&entry.name) {
                actions = row![
                    action("Cancel", Event::ConfirmRemove(None)),
                    primary(
                        if entry.built_in {
                            "Restore defaults"
                        } else {
                            "Confirm delete"
                        },
                        can_edit.then(|| Message::Slash(Event::Remove(entry.name.clone())))
                    )
                    .style(paint(Tone::Danger))
                ]
                .spacing(7)
                .align_y(Alignment::Center);
            } else if entry.customized {
                actions = actions.push(
                    primary(
                        if entry.built_in { "Reset" } else { "Delete" },
                        can_edit.then(|| {
                            Message::Slash(Event::ConfirmRemove(Some(entry.name.clone())))
                        }),
                    )
                    .style(paint(Tone::Quiet)),
                );
            }
            let mut title = row![
                text(format!("/{}", entry.name))
                    .font(iced::Font::MONOSPACE)
                    .size(17)
                    .style(text::primary),
                quiet(if entry.built_in { "Built-in" } else { "Custom" }).size(12)
            ]
            .align_y(Alignment::Center)
            .spacing(10);
            if !entry.settings.enabled {
                title = title.push(text("Disabled").style(text::danger).size(13));
            }
            let info = column![
                title.wrap(),
                text(&entry.settings.description)
                    .size(15)
                    .wrapping(text::Wrapping::WordOrGlyph),
                quiet(format!(
                    "{} · {}",
                    match entry.settings.minimum_role {
                        Role::Member => "Everyone",
                        Role::Admin => "Admins and owner",
                        Role::Owner => "Owner only",
                    },
                    scope
                ))
                .wrapping(text::Wrapping::WordOrGlyph)
            ]
            .width(Fill)
            .spacing(5);
            listing = listing.push(divider());
            listing = if compact(app) && entry.customized {
                listing.push(column![info, actions].spacing(8))
            } else {
                listing.push(row![info, actions].align_y(Alignment::Center).spacing(12))
            };
        }
        return listing.into();
    }
    let selected_channel = channel_choice(editor.channel);
    if !channels.contains(&selected_channel) {
        channels.push(selected_channel.clone());
    }
    let roles = [Role::Member, Role::Admin, Role::Owner]
        .into_iter()
        .filter(|&entry| entry <= role)
        .collect::<Vec<_>>();
    let mut form = column![settings::intro(
        if editor.editing {
            format!("Edit /{}", editor.name)
        } else {
            "New command".into()
        },
        if editor.built_in {
            "Choose who can use this built-in command and where."
        } else {
            "Create a shortcut that posts a reply in chat."
        }
    )]
    .spacing(13);
    if !editor.editing {
        let invalid =
            !editor.name.is_empty() && !relay_protocol::control::valid_slash_name(&editor.name);
        let duplicate = entries.iter().any(|e| e.name == editor.name);
        form = form.push(
            column![
                heading("Command name", 14),
                field("welcome", &editor.name)
                    .id("command-name")
                    .padding(10)
                    .on_input_maybe(can_edit.then_some(|value| Message::Slash(Event::Name(value))))
                    .on_submit(Message::FocusNext),
                if duplicate {
                    quiet("This name is already in use.").style(text::danger)
                } else if invalid {
                    quiet("Start with a lowercase letter. Use up to 32 letters, digits, - or _.")
                        .style(text::danger)
                } else {
                    quiet("Enter the name without the slash.")
                }
            ]
            .spacing(6),
        );
    }
    form = form.push(
        column![
            heading("Description in chat", 14),
            field("Welcome someone to the group", &editor.description)
                .padding(10)
                .on_input_maybe(
                    can_edit.then_some(|value| Message::Slash(Event::Description(value)))
                )
                .on_submit(Message::FocusNext),
            (editor.description.len() > 160)
                .then(|| quiet("Shorten the description to 160 bytes.").style(text::danger))
        ]
        .spacing(6),
    );
    if !editor.built_in {
        form = form.push(
            column![
                heading("Reply", 14),
                field("Welcome, {text}! — {user}", &editor.response)
                    .padding(10)
                    .on_input_maybe(
                        can_edit.then_some(|value| Message::Slash(Event::Response(value)))
                    ),
                quiet(
                    "{user} inserts the sender’s username. {text} requires input after the command."
                ),
                (editor.response.len() > 2048)
                    .then(|| quiet("Shorten the reply to 2,048 bytes.").style(text::danger))
            ]
            .spacing(6),
        );
        if !editor.response.is_empty() {
            let sample = editor
                .response
                .replace("{user}", "mira")
                .replace("{text}", "Alex");
            let example = if editor.response.contains("{text}") {
                " Alex"
            } else {
                ""
            };
            form = form.push(
                container(
                    column![
                        quiet(format!("Example  /{}{example}", editor.name))
                            .font(iced::Font::MONOSPACE)
                            .wrapping(text::Wrapping::WordOrGlyph),
                        text(sample).size(15).wrapping(text::Wrapping::WordOrGlyph)
                    ]
                    .spacing(5),
                )
                .width(Fill)
                .padding(12)
                .style(plate),
            );
        }
    }
    form = form
        .push(
            row![
                column![
                    heading("Minimum role", 14),
                    pick_list(roles, Some(editor.minimum_role), |role| Message::Slash(
                        Event::MinimumRole(role)
                    ))
                    .style(settings::selector_style)
                    .padding(9)
                    .text_size(15)
                    .width(Fill)
                ]
                .spacing(6)
                .width(Fill),
                column![
                    heading("Available in", 14),
                    pick_list(channels, Some(selected_channel), |choice| Message::Slash(
                        Event::Channel(choice.id)
                    ))
                    .style(settings::selector_style)
                    .padding(9)
                    .text_size(15)
                    .width(Fill)
                ]
                .spacing(6)
                .width(Fill),
            ]
            .spacing(10),
        )
        .push(
            row![
                checkbox(editor.enabled)
                    .label("Enabled")
                    .text_size(14)
                    .size(17)
                    .spacing(8)
                    .style(session_checkbox)
                    .on_toggle_maybe(
                        can_edit.then_some(|value| Message::Slash(Event::Enabled(value)))
                    ),
                Space::new().width(Fill),
                primary(
                    "Cancel",
                    (!app.slash.busy).then_some(Message::Slash(Event::Edit(None)))
                )
                .style(paint(Tone::Quiet)),
                primary(
                    if app.slash.busy {
                        "Saving…"
                    } else if editor.editing {
                        "Save changes"
                    } else {
                        "Create command"
                    },
                    (can_edit
                        && editor.valid()
                        && (editor.editing || !entries.iter().any(|e| e.name == editor.name)))
                    .then_some(Message::Slash(Event::Save))
                ),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        );
    form.into()
}
