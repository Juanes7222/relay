mod recorder;

use super::*;
use crate::{
    model::voice_shortcuts::Edit,
    voice_shortcuts::{Action, MODIFIER_LABELS, keycap},
};
use iced::widget::column;

fn keys(binding: &str) -> View<'static> {
    if binding.is_empty() {
        return row![icon(PLUS).size(14), text("Assign").font(MEDIUM).size(14)]
            .spacing(5)
            .align_y(Alignment::Center)
            .into();
    }
    let mut keys = row![].spacing(4).align_y(Alignment::Center);
    for key in binding.split('+') {
        keys = keys.push(
            container(text(keycap(key)).font(MEDIUM).size(14))
                .padding([4, 9])
                .style(|theme| {
                    let c = colors(theme);
                    container::Style {
                        text_color: Some(c.title),
                        background: Some(c.raised.into()),
                        border: Border::default().rounded(6).color(c.line).width(1),
                        shadow: iced::Shadow {
                            color: c.line,
                            offset: iced::Vector::new(0., 1.),
                            blur_radius: 0.,
                        },
                        ..Default::default()
                    }
                }),
        );
    }
    keys.wrap().into()
}

fn glyph(action: Action) -> char {
    match action {
        Action::Mute => MIC_OFF,
        Action::Deafen => HEADPHONE_OFF,
        Action::Microphone => MIC,
        Action::PushToTalk => KEYBOARD,
        Action::Disconnect => PHONE_OFF,
        Action::StopScreenShare => MONITOR_UP,
        Action::ToggleCamera => VIDEO,
        Action::ToggleOverlay => APP_WINDOW,
    }
}

pub(super) fn page(app: &App) -> View<'static> {
    if app.voice_shortcut_editor.open {
        return editor(app);
    }
    let mut content = column![intro(
        "Call shortcuts",
        if cfg!(windows) {
            "Choose an action to set a shortcut that works even when Relay is in the background."
        } else {
            "Choose an action to set a shortcut for the Relay window."
        }
    )]
    .spacing(3);
    for &action in Action::ALL {
        if action == Action::Mute || action == Action::StopScreenShare {
            content = content
                .push(
                    container(
                        quiet(if action == Action::Mute {
                            "Voice"
                        } else {
                            "Video & overlay"
                        })
                        .size(14)
                        .font(BOLD),
                    )
                    .padding(iced::Padding::default().top(12.).bottom(4.)),
                )
                .push(divider());
        }
        let binding = app.prefs.voice_shortcuts.get(action);
        let mut name = column![heading(action.label(), 15).wrapping(text::Wrapping::WordOrGlyph)]
            .spacing(2)
            .width(Fill);
        if unavailable(app, action) {
            name = name.push(quiet("Background shortcut unavailable").size(12));
        }
        let assigned = !binding.shortcut.is_empty();
        let badge = container(icon(glyph(action)).size(16))
            .center(32)
            .style(move |theme| {
                let c = colors(theme);
                let ink = match action {
                    Action::Disconnect => c.danger,
                    Action::ToggleCamera | Action::ToggleOverlay | Action::StopScreenShare => {
                        if c.base == DAY.base {
                            iced::color!(0x7053b0)
                        } else {
                            iced::color!(0xc9b7ff)
                        }
                    }
                    _ => c.accent,
                };
                container::Style {
                    text_color: Some(ink),
                    ..surface(ink.scale_alpha(0.1), 10.)
                }
            });
        let key = keys(&binding.shortcut);
        let control = row![key, assigned.then(|| icon(PENCIL).size(14))]
            .align_y(Alignment::Center)
            .spacing(14);
        let entry: View = if app.width * 100. / f32::from(app.prefs.scale) < 700. && assigned {
            column![name, control].spacing(6).width(Fill).into()
        } else {
            row![name, control]
                .spacing(10)
                .align_y(Alignment::Center)
                .width(Fill)
                .into()
        };
        content = content.push(
            button(row![badge, entry].spacing(12).align_y(Alignment::Center))
                .width(Fill)
                .style(paint(Tone::Quiet))
                .padding([7, 10])
                .on_press(Message::EditVoiceShortcut(Edit::Select(action))),
        );
    }
    content
        .push(divider())
        .push(
            command(
                "Change the hold-to-talk key in Audio",
                Message::Pane(Pane::Preferences),
            )
            .style(paint(Tone::Link)),
        )
        .into()
}

fn unavailable(app: &App, action: Action) -> bool {
    cfg!(windows)
        && app.platform.is_some()
        && !app.prefs.voice_shortcuts.get(action).shortcut.is_empty()
        && !app.global_voice_shortcut(action)
}

fn editor(app: &App) -> View<'static> {
    let editor = &app.voice_shortcut_editor;
    let action = editor.action;
    let saved = &app.prefs.voice_shortcuts.get(action).shortcut;
    let draft = &editor.draft.shortcut;
    let changed = draft != saved;
    let recording = editor.recording;
    let small = compact(app);
    let retry = unavailable(app, action);
    let edit = Message::EditVoiceShortcut;
    let (label, help) = if recording {
        (
            "Recording",
            "Press a combination or a function key. Esc stops recording.",
        )
    } else if changed && draft.is_empty() {
        (
            "Remove shortcut?",
            "Your current shortcut will keep working until you save.",
        )
    } else if changed {
        (
            "New shortcut",
            "Save this combination to use it during calls.",
        )
    } else if retry {
        (
            "Shortcut unavailable",
            "Windows could not register this shortcut. Retry or record a new one.",
        )
    } else if editor.captured {
        (
            "Current shortcut",
            "This combination is already saved for this action.",
        )
    } else if saved.is_empty() {
        ("No shortcut yet", "Select Record, then try Ctrl + | or F9.")
    } else {
        (
            "Current shortcut",
            "Click the keys or select Record to change this shortcut.",
        )
    };

    let held = if recording {
        MODIFIER_LABELS
            .into_iter()
            .filter(|(modifier, _)| editor.modifiers.contains(*modifier))
            .map(|(_, label)| label)
            .chain(["…"])
            .collect::<Vec<_>>()
            .join("+")
    } else {
        draft.clone()
    };
    let title = row![
        symbol(glyph(action)),
        column![
            quiet(if saved.is_empty() {
                "Set shortcut"
            } else {
                "Edit shortcut"
            })
            .font(MEDIUM),
            heading(action.label(), if small { 21 } else { 26 })
                .font(BOLD)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(2)
        .width(Fill),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let hint: View = if let Some(error) = &editor.error {
        row![
            icon(CIRCLE_ALERT).style(text::danger),
            text(error.clone()).style(text::danger).size(14)
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    } else {
        quiet(help).size(14).center().into()
    };
    let record = command(
        if recording {
            "Stop recording"
        } else if changed || editor.captured {
            "Record again"
        } else {
            "Record"
        },
        edit(Edit::Record),
    )
    .style(paint(if changed || recording || retry {
        Tone::Subtle
    } else {
        Tone::Primary
    }));
    let mut actions = row![
        command("Cancel", edit(Edit::Cancel)).style(paint(Tone::Quiet)),
        record,
    ]
    .align_y(Alignment::Center)
    .spacing(8);
    if !recording && (changed || retry) {
        actions = actions.push(primary(
            if changed { "Save shortcut" } else { "Retry" },
            Some(edit(Edit::Apply)),
        ));
    }

    let mut content = column![
        title,
        recorder::stage(label, &held, recording, small),
        container(hint).center_x(Fill),
        container(actions.wrap()).center_x(Fill),
    ]
    .spacing(if small { 12 } else { 18 });
    let default = action.binding().shortcut;
    let restore = !default.is_empty() && *draft != default;
    if !recording && (!saved.is_empty() || !draft.is_empty() || restore) {
        let mut tools = row![].spacing(6).align_y(Alignment::Center);
        if !draft.is_empty() {
            tools = tools.push(command("Clear", edit(Edit::Clear)).style(paint(Tone::Quiet)));
        }
        if restore {
            tools =
                tools.push(command("Restore default", edit(Edit::Reset)).style(paint(Tone::Link)));
        }
        let mut details = row![].spacing(10).align_y(Alignment::Center);
        if changed && !saved.is_empty() {
            details = details.push(quiet("Saved shortcut")).push(keys(saved));
        } else if cfg!(windows) && !retry && !draft.is_empty() {
            details = details
                .push(icon(MONITOR).size(15))
                .push(quiet("Works in the background during calls"));
        }
        let footer: View = if app.width * 100. / f32::from(app.prefs.scale) < 700. {
            column![details.wrap(), tools].spacing(6).into()
        } else {
            row![container(details.wrap()).width(Fill), tools]
                .align_y(Alignment::Center)
                .into()
        };
        content = content.push(divider()).push(footer);
    }
    container(content.width(Fill).max_width(640))
        .center_x(Fill)
        .into()
}
