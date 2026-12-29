use super::*;
use crate::{model::voice_shortcuts::Edit, voice_shortcuts::Action};
use iced::widget::column;

fn keys(binding: &str) -> View<'static> {
    if binding.is_empty() {
        return quiet("Unassigned").into();
    }
    let mut keys = row![].spacing(4).align_y(Alignment::Center);
    for key in binding.split('+') {
        keys = keys.push(
            container(text(key.to_owned()).font(iced::Font::MONOSPACE).size(13))
                .padding([4, 8])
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
        "Select an action to record or type a shortcut for this device."
    )]
    .spacing(6);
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
        if binding.global && !binding.shortcut.is_empty() {
            name = name.push(
                quiet(if app.global_voice_shortcut(action) {
                    "Works in the background"
                } else {
                    "Background unavailable · Relay only"
                })
                .size(12),
            );
        }
        let info = row![icon(glyph(action)).size(17).width(20), name]
            .spacing(12)
            .align_y(Alignment::Center);
        let key = keys(&binding.shortcut);
        let entry: View = if compact(app) && !binding.shortcut.is_empty() {
            column![
                info,
                container(key).padding(iced::Padding::default().left(32.))
            ]
            .spacing(6)
            .width(Fill)
            .into()
        } else {
            row![info, key]
                .spacing(10)
                .align_y(Alignment::Center)
                .width(Fill)
                .into()
        };
        content = content.push(
            button(
                row![entry, icon(CHEVRON_RIGHT).size(15)]
                    .spacing(14)
                    .align_y(Alignment::Center),
            )
            .width(Fill)
            .style(paint(Tone::Quiet))
            .padding([9, 10])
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

fn editor(app: &App) -> View<'static> {
    let editor = &app.voice_shortcut_editor;
    let binding = app.prefs.voice_shortcuts.get(editor.action);
    let edit = Message::EditVoiceShortcut;
    let save = (!editor.recording
        && (&editor.draft != binding
            || (binding.global
                && !binding.shortcut.is_empty()
                && !app.global_voice_shortcut(editor.action))))
    .then_some(edit(Edit::Apply));
    let mut form = column![
        row![symbol(glyph(editor.action)),intro(editor.action.label(),"This shortcut works during an active call.")].spacing(12).align_y(Alignment::Center),
        row![quiet("Current shortcut"), keys(&binding.shortcut)].spacing(12).align_y(Alignment::Center),
        divider(),
        column![
            heading("New shortcut",15),
            row![
                field("Ctrl+Shift+M or F9",&editor.draft.shortcut).icon(field_icon(KEYBOARD))
                    .on_input_maybe((!editor.recording).then_some(|s| Message::EditVoiceShortcut(Edit::Shortcut(s))))
                    .on_submit_maybe(save.clone()),
                command(if editor.recording {"Stop recording"} else {"Record"},edit(Edit::Record))
                    .style(paint(if editor.recording {Tone::Selected} else {Tone::Subtle}))
            ].align_y(Alignment::Center).spacing(10),
            quiet(if editor.recording { "Press a combination or function key. Esc cancels recording." }
                else if editor.draft.shortcut.is_empty() && !binding.shortcut.is_empty() { "Apply to remove this shortcut." }
                else {"Use Ctrl or Alt with a letter or digit, or a function key. Ctrl+F is reserved for search."}),
            editor.error.map(|error|text(error).size(14).style(text::danger)),
            row![
                command("Clear",edit(Edit::Clear)).style(paint(Tone::Quiet)),
                command("Restore default",edit(Edit::Reset)).style(paint(Tone::Link))
            ].spacing(6)
        ].spacing(9)
    ].spacing(20);
    if cfg!(windows) {
        form = form.push(
            checkbox(editor.draft.global)
                .label("Work when Relay is in the background")
                .style(session_checkbox)
                .text_size(15)
                .size(17)
                .spacing(10)
                .on_toggle(move |value| edit(Edit::Global(value))),
        );
    }
    form.push(divider())
        .push(
            row![
                Space::new().width(Fill),
                command("Cancel", edit(Edit::Cancel)).style(paint(Tone::Quiet)),
                primary("Apply shortcut", save)
            ]
            .align_y(Alignment::Center)
            .spacing(8),
        )
        .into()
}
