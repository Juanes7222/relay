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
    let mut listing = column![
        row![
            heading("Slash commands", 18).width(Fill),
            primary(
                "Refresh",
                can_edit.then_some(Message::Slash(Event::ReloadSettings))
            ),
        ]
        .align_y(Alignment::Center)
        .spacing(8)
    ]
    .spacing(10);
    let entries = match &app.slash.settings {
        Load::Idle | Load::Loading => {
            let status = if app.online() {
                "Loading commands…"
            } else {
                "Connect to manage commands."
            };
            return section(listing.push(quiet(status)).into());
        }
        Load::Failed(reason) => return section(listing.push(quiet(reason)).into()),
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
    for entry in entries {
        let scope = channel_choice(entry.settings.channel_id);
        let mut line = row![
            column![
                heading(format!("/{}", entry.name), 15),
                quiet(&entry.settings.description),
                quiet(format!(
                    "{} · {} · {}",
                    entry.settings.minimum_role,
                    scope,
                    if entry.settings.enabled {
                        "Enabled"
                    } else {
                        "Disabled"
                    }
                )),
            ]
            .spacing(3)
            .width(Fill),
            primary(
                "Edit",
                can_edit.then(|| Message::Slash(Event::Edit(Some(entry.name.clone()))))
            ),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if app.slash.confirming.as_ref() == Some(&entry.name) {
            line = line
                .push(primary(
                    if entry.built_in {
                        "Restore defaults"
                    } else {
                        "Confirm delete"
                    },
                    can_edit.then(|| Message::Slash(Event::Remove(entry.name.clone()))),
                ))
                .push(action("Cancel", Event::ConfirmRemove(None)));
        } else if entry.customized {
            line = line.push(primary(
                if entry.built_in { "Reset" } else { "Delete" },
                can_edit.then(|| Message::Slash(Event::ConfirmRemove(Some(entry.name.clone())))),
            ));
        }
        listing = listing.push(line);
    }

    let editor = &app.slash.editor;
    let selected_channel = channel_choice(editor.channel);
    if !channels.contains(&selected_channel) {
        channels.push(selected_channel.clone());
    }
    let roles = [Role::Member, Role::Admin, Role::Owner]
        .into_iter()
        .filter(|&entry| entry <= role)
        .collect::<Vec<_>>();
    let mut form = column![
        row![
            heading(
                if editor.editing {
                    format!("Edit /{}", editor.name)
                } else {
                    "New command".into()
                },
                18
            )
            .width(Fill),
            editor.editing.then(|| action("Cancel", Event::Edit(None)))
        ]
        .align_y(Alignment::Center)
    ]
    .spacing(10);
    if !editor.editing {
        form = form.push(
            field("Command name", &editor.name)
                .on_input_maybe(can_edit.then_some(|value| Message::Slash(Event::Name(value)))),
        );
    }
    form = form.push(
        field("Description shown in chat", &editor.description)
            .on_input_maybe(can_edit.then_some(|value| Message::Slash(Event::Description(value)))),
    );
    if !editor.built_in {
        form =
            form.push(field("Response", &editor.response).on_input_maybe(
                can_edit.then_some(|value| Message::Slash(Event::Response(value))),
            ))
            .push(quiet(
                "Use {user} for the caller’s username and {text} for required input.",
            ));
    }
    form = form
        .push(
            row![
                column![
                    quiet("Minimum role"),
                    pick_list(roles, Some(editor.minimum_role), |role| Message::Slash(
                        Event::MinimumRole(role)
                    ))
                    .style(settings::selector_style)
                    .width(Fill)
                ]
                .spacing(4)
                .width(Fill),
                column![
                    quiet("Available in"),
                    pick_list(channels, Some(selected_channel), |choice| Message::Slash(
                        Event::Channel(choice.id)
                    ))
                    .style(settings::selector_style)
                    .width(Fill)
                ]
                .spacing(4)
                .width(Fill),
            ]
            .spacing(10),
        )
        .push(
            row![
                checkbox(editor.enabled).label("Enabled").on_toggle_maybe(
                    can_edit.then_some(|value| Message::Slash(Event::Enabled(value)))
                ),
                Space::new().width(Fill),
                primary(
                    if app.slash.busy {
                        "Saving…"
                    } else if editor.editing {
                        "Save changes"
                    } else {
                        "Create command"
                    },
                    (can_edit && editor.valid()).then_some(Message::Slash(Event::Save))
                ),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        );
    column![section(form.into()), section(listing.into())]
        .spacing(14)
        .into()
}
