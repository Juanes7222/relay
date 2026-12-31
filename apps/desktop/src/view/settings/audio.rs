use super::*;
use iced::widget::{column, progress_bar};
use relay_media_server::devices::{TestKind, TestStatus};

#[derive(Clone, PartialEq)]
struct Route {
    value: String,
    label: String,
}

impl std::fmt::Display for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

// Preserve the full device identifier in preferences, even when two devices share a name.
fn routes(
    devices: &[relay_media_server::devices::AudioDevice],
    input: bool,
    value: &str,
) -> (Vec<Route>, Route) {
    let defaults: &[&str] = if input {
        &["System microphone", "Off"]
    } else {
        &["Current system output", "Follow system output", "Off"]
    };
    let mut items: Vec<_> = defaults
        .iter()
        .map(|name| Route {
            value: name.to_string(),
            label: name.to_string(),
        })
        .collect();
    let mut occurrences = std::collections::HashMap::new();
    for device in devices
        .iter()
        .filter(|d| if input { d.input } else { d.output })
    {
        let n = occurrences.entry(&device.name).or_insert(0);
        *n += 1;
        let label = if *n == 1 {
            device.name.clone()
        } else {
            format!("{} ({n})", device.name)
        };
        items.push(Route {
            value: device_label(device),
            label,
        });
    }
    let selected = items
        .iter()
        .find(|r| r.value == value)
        .cloned()
        .unwrap_or_else(|| {
            let name = value.rsplit_once(" · ").map_or(value, |(name, _)| name);
            Route {
                value: value.to_owned(),
                label: name.to_owned(),
            }
        });
    (items, selected)
}

fn device(app: &App, input: bool) -> View<'static> {
    let value = if input {
        &app.prefs.input
    } else {
        &app.prefs.output
    };
    let (items, selected) = routes(&app.devices, input, value);
    let waiting = app.call.as_ref().is_some_and(|call| {
        if input {
            call.microphone && call.audio.waiting_for_input
        } else {
            call.audio.waiting_for_output
        }
    });
    let detail = if waiting {
        "Waiting for the selected device to reconnect."
    } else if !app.refreshing_devices && !items.contains(&selected) {
        "Device not listed. Reconnect it or select another."
    } else {
        match (input, selected.value.as_str()) {
            (true, "Off") => "Microphone capture is disabled.",
            (true, _) if app.call.as_ref().is_some_and(|call| call.microphone) => {
                "Microphone enabled for this call."
            }
            (true, _) if app.call.is_none() => {
                "Hear yourself as you speak. Use headphones to avoid feedback."
            }
            (true, _) => "Enable your mic in a call to see its level.",
            (false, "Off") => "Call audio and confirmation sounds are off.",
            (false, "Follow system output") => "Switches when your system output changes.",
            (false, "Current system output") => "Keeps the output selected when playback starts.",
            (false, _) => "Playback stays on this device.",
        }
    };
    let (glyph, title) = if input {
        (MIC, "Microphone")
    } else {
        (HEADPHONES, "Playback output")
    };
    let mut content = column![
        row![symbol(glyph), heading(title, 17)]
            .spacing(12)
            .align_y(Alignment::Center),
        pick_list(items, Some(selected), move |route| Message::Pref(
            if input {
                Pref::Input(route.value)
            } else {
                Pref::Output(route.value)
            }
        ))
        .width(Fill)
        .text_size(15)
        .padding(11)
        .style(selector_style),
        quiet(detail)
    ]
    .spacing(10)
    .width(Fill);
    if input
        && let Some(call) = app
            .call
            .as_ref()
            .filter(|call| call.microphone && call.audio.input.is_some() && !waiting)
    {
        content = content.push(level(call.audio.input_peak));
    }
    let kind = if input {
        TestKind::Microphone
    } else {
        TestKind::Output
    };
    let test = app.audio_test.as_ref();
    let status = test
        .filter(|test| test.kind == kind)
        .map(|test| test.status());
    let enabled =
        app.can_test_audio() && value != "Off" && !test.is_some_and(|test| test.status().active());
    let controls = if status.is_some_and(TestStatus::active) {
        command("Stop test", Message::StopAudioTest).style(paint(Tone::Subtle))
    } else {
        primary(
            if input {
                "Test microphone"
            } else {
                "Play test tone"
            },
            enabled.then_some(Message::StartAudioTest(kind)),
        )
        .style(paint(Tone::Subtle))
    };
    content = content.push(controls);
    if let Some(status) = status {
        content = content.push(test_status(status));
    }
    container(content)
        .width(Fill)
        .padding(16)
        .style(panel)
        .into()
}

fn level(peak: f32) -> View<'static> {
    row![
        quiet("Input level"),
        progress_bar(0.0..=1.0, peak.clamp(0., 1.))
            .girth(6)
            .style(|theme| {
                let c = colors(theme);
                progress_bar::Style {
                    background: c.line.into(),
                    bar: c.live.into(),
                    border: Border::default().rounded(4),
                }
            })
    ]
    .align_y(Alignment::Center)
    .spacing(10)
    .into()
}

fn test_status(status: TestStatus) -> View<'static> {
    match status {
        TestStatus::Starting => quiet("Opening your audio device…").into(),
        TestStatus::Monitoring { peak, audible } => column![
            heading(
                if audible {
                    "Listening live"
                } else {
                    "Checking input level"
                },
                14
            ),
            level(peak),
            quiet(if audible {
                "Your voice plays through the selected output. Select Stop test when you’re done."
            } else {
                "Playback is off. Select an output to hear yourself."
            }),
        ]
        .spacing(8)
        .into(),
        TestStatus::Playing => quiet("Playing the test tone…").into(),
        TestStatus::Complete => {
            quiet("Tone finished. If you didn’t hear it, check the output and system volume.")
                .into()
        }
        TestStatus::Failed(error) => row![
            icon(CIRCLE_ALERT).style(text::danger),
            text(error).size(13).style(text::danger)
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into(),
    }
}

pub(super) fn page(app: &App) -> View<'static> {
    let devices: View = if compact(app) {
        column![device(app, true), device(app, false)]
            .spacing(12)
            .into()
    } else {
        row![device(app, true), device(app, false)]
            .spacing(16)
            .into()
    };
    let prefs = &app.prefs;
    let key_changed = !app.shortcut.trim().is_empty() && app.shortcut.trim() != prefs.shortcut;
    let submit = key_changed.then_some(Message::Pref(Pref::Shortcut));
    let hold_hint = if prefs.push_to_talk {
        format!(
            "Hold {} to speak while your microphone is enabled.",
            prefs.shortcut
        )
    } else {
        "Turn on to transmit only while holding a key.".into()
    };
    let key_field = field("F8 or Ctrl+Shift+F8", &app.shortcut)
        .padding(9)
        .icon(field_icon(KEYBOARD))
        .on_input(|value| Message::AdminField(AdminField::Shortcut, value))
        .on_submit_maybe(submit.clone());
    let key_controls = row![
        container(key_field).width(Fill).max_width(220),
        primary("Apply key", submit).padding([9, 12])
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let key_setting: View = if compact(app) {
        column![heading("Hold-to-talk key", 14), key_controls]
            .spacing(6)
            .into()
    } else {
        row![
            heading("Hold-to-talk key", 14).width(Fill),
            container(key_controls).width(320)
        ]
        .align_y(Alignment::Center)
        .into()
    };
    let mode = column![
        switch(
            "Push-to-talk",
            hold_hint,
            prefs.push_to_talk,
            Some(Pref::PushToTalk)
        ),
        key_setting
    ]
    .spacing(10);
    column![
        row![
            intro("Voice & audio", "Choose what you use to speak and listen."),
            button(
                row![
                    icon(REFRESH_CW).size(15),
                    text(if app.refreshing_devices {
                        "Scanning…"
                    } else if compact(app) {
                        "Refresh"
                    } else {
                        "Refresh devices"
                    })
                    .size(14)
                    .font(MEDIUM)
                ]
                .spacing(8)
                .align_y(Alignment::Center)
            )
            .style(paint(Tone::Subtle))
            .padding([9, 12])
            .on_press_maybe((!app.refreshing_devices).then_some(Message::RefreshDevices))
        ]
        .spacing(12)
        .align_y(Alignment::Center),
        devices,
        app.call
            .is_some()
            .then(|| quiet("Leave the call to test your audio devices.")),
        divider(),
        heading("Microphone controls", 18),
        mode,
        switch(
            "Noise suppression",
            "Reduce background sounds like fans and keyboard taps.",
            prefs.noise,
            Some(Pref::Noise)
        ),
        switch(
            "Echo cancellation",
            "Reduce the echo others hear when you use speakers.",
            prefs.echo,
            Some(Pref::Echo)
        ),
        divider(),
        button(
            row![
                icon(KEYBOARD).size(19),
                text("Call shortcuts").font(MEDIUM).size(15).width(Fill),
                icon(CHEVRON_RIGHT).size(17)
            ]
            .spacing(10)
            .align_y(Alignment::Center)
        )
        .on_press(Message::Pane(Pane::Shortcuts))
        .style(paint(Tone::Link))
        .padding([9, 4])
        .width(Fill)
    ]
    .spacing(19)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_device_names_still_select_the_saved_endpoint() {
        let host = cpal::ALL_HOSTS[0];
        let devices = ["first", "second"].map(|id| relay_media_server::devices::AudioDevice {
            id: cpal::DeviceId(host, id.into()),
            name: "USB headset".into(),
            input: true,
            output: false,
        });
        let value = device_label(&devices[1]);
        let (list, selected) = routes(&devices, true, &value);
        assert_eq!(selected.value, value);
        assert_ne!(list[2].label, selected.label);
        let (list, saved) = routes(&[], true, &value);
        assert!(!list.contains(&saved));
        assert_eq!(saved.value, value);
    }
}
