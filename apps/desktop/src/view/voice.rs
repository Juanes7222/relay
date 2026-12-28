use super::*;
use crate::model::ActiveCall;
use iced::widget::column;
use relay_media_server::video::{MAX_VIDEO_SUBSCRIPTIONS, SourceKind, codec::ProfilePreset};
use relay_protocol::v1::VideoSourceKind;

use crate::video::{Action as Video, AudioMode, ViewState};

fn mic_status(app: &App, call: &ActiveCall) -> &'static str {
    if call.deafened {
        "Deafened"
    } else if call.muted {
        "Muted"
    } else if !call.microphone {
        "Listening only"
    } else if call.audio.waiting_for_input {
        "Waiting for microphone"
    } else if call.audio.input.is_none() {
        "Opening microphone"
    } else if call.audio.talking {
        "Speaking"
    } else if app.prefs.push_to_talk {
        "Push-to-talk"
    } else {
        "Microphone on"
    }
}

pub(super) fn controls<'a>(app: &'a App, call: &'a ActiveCall) -> View<'a> {
    let name = app
        .account
        .as_ref()
        .and_then(|a| a.catalog.channel(call.handle.channel))
        .map_or("Voice room", |ch| ch.name.as_str());
    let connected = call.status == "Connected";
    let info = button(
        row![
            icon(if connected { AUDIO_LINES } else { ACTIVITY })
                .size(23)
                .style(if connected {
                    text::success
                } else {
                    text::primary
                }),
            column![
                heading(name, 15),
                quiet(format!("{} · {}", call.status, mic_status(app, call))).size(12)
            ]
            .spacing(3)
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .padding([6, 10])
    .on_press(Message::Pane(Pane::Voice))
    .style(paint(Tone::Quiet));
    let mic = if call.microphone {
        "Mic off"
    } else {
        "Enable mic"
    };
    let mut controls = row![
        command(mic, Message::Mic).style(paint(if call.microphone {
            Tone::Live
        } else {
            Tone::Subtle
        })),
        tool(
            if call.muted { MIC_OFF } else { MIC },
            if call.muted {
                "Unmute (Ctrl+Shift+M)"
            } else {
                "Mute (Ctrl+Shift+M)"
            },
            Message::Mute,
            if call.muted {
                Tone::Danger
            } else {
                Tone::Subtle
            }
        ),
        tool(
            if call.deafened {
                HEADPHONE_OFF
            } else {
                HEADPHONES
            },
            if call.deafened {
                "Undeafen (Ctrl+Shift+D)"
            } else {
                "Deafen (Ctrl+Shift+D)"
            },
            Message::Deafen,
            if call.deafened {
                Tone::Danger
            } else {
                Tone::Subtle
            }
        ),
        tool(
            KEYBOARD,
            if app.prefs.push_to_talk {
                "Disable push-to-talk"
            } else {
                "Enable push-to-talk"
            },
            Message::Pref(Pref::PushToTalk(!app.prefs.push_to_talk)),
            if app.prefs.push_to_talk {
                Tone::Selected
            } else {
                Tone::Subtle
            }
        ),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    if !compact(app) && app.prefs.push_to_talk {
        controls = controls.push(quiet(format!("PTT · {}", app.prefs.shortcut)).font(MEDIUM));
    }
    controls = controls.push(tool(
        SETTINGS_2,
        "Audio settings",
        Message::Pane(Pane::Preferences),
        Tone::Quiet,
    ));
    let bar = row![
        container(info).width(Fill),
        context::area(controls, MenuTarget::Audio),
        tool(PHONE_OFF, "Leave voice room", Message::Leave, Tone::Danger)
    ]
    .spacing(14)
    .align_y(Alignment::Center);
    let mut panel = column![bar].spacing(6);
    let mut sharing = row![].spacing(8).align_y(Alignment::Center);
    let mut sharing_active = false;
    for kind in SourceKind::ALL {
        if call.video.request.capture[kind as usize]
            .as_ref()
            .is_some_and(|source| source.live)
        {
            sharing_active = true;
            let (status, action) = match kind {
                SourceKind::Camera => ("Camera on", "Stop camera"),
                SourceKind::Screen => ("Sharing screen", "Stop sharing"),
            };
            sharing = sharing.push(quiet(status)).push(
                command(action, Message::Video(Video::Stop(kind))).style(paint(Tone::Danger)),
            );
        }
    }
    if sharing_active {
        panel = panel.push(sharing);
    }
    container(panel)
        .padding(if compact(app) { [7, 10] } else { [10, 18] })
        .width(Fill)
        .style(|theme| surface(colors(theme).sidebar, 0.))
        .into()
}

pub(super) fn room(app: &App) -> View<'_> {
    let Some((call, account)) = app.call.as_ref().zip(app.account.as_ref()) else {
        return container(
            column![
                icon(HEADPHONES).size(36),
                heading("Call ended", 23),
                quiet("Choose a voice room to join again.")
            ]
            .align_x(Alignment::Center)
            .spacing(12),
        )
        .center(Fill)
        .into();
    };
    let own = account.profile.user.id.to_string();
    let sources = if call.roster.is_empty() {
        &call.audio.participants
    } else {
        &call.roster
    };
    let other = sources.iter().filter(|id| **id != own);
    let mut cards = vec![participant(
        &own,
        format!("{} (you)", account.profile.user.username),
        mic_status(app, call),
        call.audio.talking,
        app.prefs.reduce_motion,
        None,
    )];
    for id in other {
        let name = app
            .members
            .iter()
            .find(|member| member.user_id.to_string() == *id)
            .map_or_else(
                || format!("Participant {}", id.get(..8).unwrap_or(id)),
                |m| m.username.clone(),
            );
        let gain = call.gains.get(id).copied().unwrap_or(1.);
        let talking = gain > 0. && call.audio.audible.contains(id);
        let card = participant(
            id,
            name,
            if gain == 0. {
                "Muted for you"
            } else if talking {
                "Speaking"
            } else {
                "Listening"
            },
            talking,
            app.prefs.reduce_motion,
            Some(gain),
        );
        cards.push(
            if let Ok(uid) = uuid::Uuid::parse_str(id)
                && app.members.iter().any(|m| m.user_id == uid)
            {
                context::area(card, MenuTarget::Member(uid))
            } else {
                card
            },
        );
    }
    let count = cards.len();
    let columns = if compact(app) || count == 1 {
        1
    } else if app.width * 100. / f32::from(app.prefs.scale) >= 1100. && count >= 3 {
        3
    } else {
        2
    };
    let mut peers = column![].spacing(12);
    let mut cards = cards.into_iter();
    while cards.len() > 0 {
        let mut group = row![].spacing(12);
        for _ in 0..columns {
            group = group.push(
                cards
                    .next()
                    .unwrap_or_else(|| Space::new().width(Fill).into()),
            );
        }
        peers = peers.push(group);
    }
    let rtt = call
        .network
        .ice_rtt_ms
        .map_or_else(|| "—".into(), |ms| format!("{ms:.0} ms"));
    let route = match call.network.turn_relay {
        Some(true) => "TURN relay",
        Some(false) => "Direct",
        None => "Detecting",
    };
    let level = column![
        heading("Microphone", 16),
        text(if call.audio.waiting_for_input {
            "Waiting for selected microphone"
        } else if call.microphone {
            "Microphone level"
        } else {
            "Microphone disabled"
        })
        .size(13),
        iced::widget::progress_bar(0.0..=1.0, call.audio.input_peak.clamp(0.0, 1.0)).girth(7),
        text(if call.audio.waiting_for_output {
            "Waiting for selected speaker or headset"
        } else {
            "Output follows your audio preference"
        })
        .size(13),
    ]
    .spacing(7);
    let diagnostics = column![
        heading("Connection diagnostics", 16),
        text(format!("ICE RTT {rtt}   ·   {route}")).size(14),
        text(format!(
            "Jitter {:.1} ms   ·   Playout buffer {} ms",
            call.network.max_rtp_jitter_ms, call.audio.playout.current_target_ms
        ))
        .size(14),
        text(format!(
            "RTP lost {}   ·   Underruns {}   ·   Overruns {}",
            call.network.packets_lost, call.audio.underruns, call.audio.overruns
        ))
        .size(14),
        text(format!(
            "Signaling resumes {}   ·   Negotiations {}",
            call.network.signaling_resumes, call.network.negotiations
        ))
        .size(14),
    ]
    .spacing(7);

    let mut content = column![
        row![
            heading(format!("In the room  ·  {count}"), 18).width(Fill),
            quiet(call.status)
                .font(MEDIUM)
                .style(if call.status == "Connected" {
                    text::success
                } else {
                    text::primary
                })
        ]
        .align_y(Alignment::Center),
        peers,
    ]
    .spacing(18)
    .padding(24);
    if count == 1 && call.status == "Connected" {
        content = content.push(quiet(
            "You’re the first here. Others can join from Voice rooms.",
        ));
    }
    if call.video.available {
        content = content.push(section(video(app, &call.video)));
    }
    if call.microphone || call.audio.waiting_for_output {
        content = content.push(section(level.into()));
    }
    if app.diagnostics {
        content = content.push(section(diagnostics.into()));
    }
    scrollable(container(content.max_width(1000)).center_x(Fill))
        .direction(vertical_scroll())
        .height(Fill)
        .into()
}

fn video<'a>(app: &'a App, state: &'a ViewState) -> View<'a> {
    let mut panel = column![
        row![
            heading("Video and screen sharing", 18).width(Fill),
            button(
                text(if state.finding {
                    "Finding sources…"
                } else {
                    "Capture sources"
                })
                .size(13)
            )
            .style(paint(Tone::Subtle))
            .on_press_maybe((!state.finding).then_some(Message::Video(Video::FindSources))),
        ]
        .align_y(Alignment::Center),
    ]
    .spacing(12);
    if !state.sources.is_empty() {
        panel = panel.push(
            row![
                pick_list(
                    state.sources.as_slice(),
                    None::<&crate::video::Source>,
                    |source| Message::Video(Video::Pick(source))
                )
                .placeholder("Choose a camera, display, or window")
                .width(Fill),
                pick_list(ProfilePreset::ALL, Some(state.request.preset), |preset| {
                    Message::Video(Video::Quality(preset))
                })
                .width(160),
            ]
            .spacing(10),
        );
    }
    for kind in SourceKind::ALL {
        let i = kind as usize;
        if let Some(selection) = &state.request.capture[i] {
            let start = match kind {
                SourceKind::Camera => "Enable camera",
                SourceKind::Screen => "Share this source",
            };
            let mut preview = column![
                heading(selection.source.name.as_str(), 15),
                quiet(state.status[i].as_str()).size(13),
            ]
            .spacing(8);
            if let Some(image) = &state.previews[i] {
                preview = preview.push(
                    iced::widget::image(image.clone())
                        .height(160)
                        .width(Fill)
                        .content_fit(iced::ContentFit::Contain),
                );
            }
            if !selection.live {
                if kind == SourceKind::Screen {
                    let mut modes = vec![AudioMode::Off, AudioMode::System];
                    if selection.source.supports_application_audio() {
                        modes.push(AudioMode::Application);
                    }
                    preview = preview.push(pick_list(modes, Some(selection.audio), |mode| {
                        Message::Video(Video::Audio(mode))
                    }));
                }
                preview = preview.push(
                    row![
                        button(text(start).size(13))
                            .on_press_maybe(
                                state.previews[i]
                                    .is_some()
                                    .then_some(Message::Video(Video::Confirm(kind)))
                            )
                            .style(paint(Tone::Selected)),
                        command("Cancel", Message::Video(Video::Stop(kind)))
                            .style(paint(Tone::Subtle)),
                    ]
                    .spacing(8),
                );
            }
            if selection.live && selection.audio != AudioMode::Off {
                preview = preview.push(quiet(selection.audio.to_string()).size(13));
            }
            if app.diagnostics && !state.metrics[i].is_empty() {
                preview = preview.push(quiet(state.metrics[i].as_str()).size(12));
            }
            panel = panel.push(preview);
        }
    }
    if let Some(error) = &state.error {
        panel = panel.push(text(error).size(13).style(text::danger));
    }
    let mut stream_grid = column![].spacing(10);
    let mut stream_row = row![].spacing(10);
    let columns = if compact(app) { 1 } else { 2 };
    let mut in_row = 0;
    for publication in state.catalog.publications.iter().filter(|p| !p.local) {
        let owner = app
            .members
            .iter()
            .find(|member| member.user_id.to_string() == publication.user_id)
            .map(|member| member.username.as_str())
            .unwrap_or(&publication.user_id);
        let source = if publication.kind == VideoSourceKind::Camera as i32 {
            "Camera"
        } else {
            "Screen"
        };
        let subscribed = state.request.watching.contains(&publication.id);
        let mut card = column![
            row![
                heading(format!("{owner} · {source}"), 14).width(Fill),
                button(text(if subscribed { "Stop watching" } else { "Watch" }).size(13))
                    .on_press_maybe(
                        (subscribed || state.request.watching.len() < MAX_VIDEO_SUBSCRIPTIONS)
                            .then_some(Message::Video(Video::Watch(publication.id)))
                    )
                    .style(paint(Tone::Subtle)),
            ]
            .align_y(Alignment::Center)
        ]
        .spacing(8)
        .width(Fill);
        if let Some(image) = state.frames.get(&publication.id) {
            card = card.push(
                iced::widget::image(image.clone())
                    .height(210)
                    .width(Fill)
                    .content_fit(iced::ContentFit::Contain),
            );
            if app.diagnostics
                && let Some(decoder) = state.decoders.get(&publication.id)
            {
                card = card.push(quiet(*decoder).size(12));
            }
        } else if subscribed {
            card = card.push(quiet("Waiting for video…").size(13));
        }
        if subscribed && publication.has_audio {
            card = card.push(
                command(
                    if state.muted_audio.contains(&publication.id) {
                        "Unmute shared audio"
                    } else {
                        "Mute shared audio"
                    },
                    Message::Video(Video::MuteShared(publication.id)),
                )
                .style(paint(Tone::Subtle)),
            );
        }
        stream_row = stream_row.push(
            container(card)
                .width(Fill)
                .padding(10)
                .style(|theme| surface(colors(theme).raised, 10.)),
        );
        in_row += 1;
        if in_row == columns {
            stream_grid = stream_grid.push(stream_row);
            stream_row = row![].spacing(10);
            in_row = 0;
        }
    }
    if in_row > 0 {
        stream_grid = stream_grid.push(stream_row);
    }
    panel.push(stream_grid).into()
}

fn participant(
    id: &str,
    name: String,
    status: &'static str,
    talking: bool,
    reduce_motion: bool,
    gain: Option<f32>,
) -> View<'static> {
    let state = if talking {
        View::from(
            row![
                icon(AUDIO_LINES).size(15).style(text::success),
                text(status).size(13).font(MEDIUM).style(text::success)
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
    } else {
        quiet(status).into()
    };
    let mut card = column![
        art::speaker(id, talking, reduce_motion),
        heading(name, 17),
        state,
    ]
    .spacing(9)
    .align_x(Alignment::Center)
    .width(Fill);
    if let Some(gain) = gain {
        let id = id.to_owned();
        card = card.push(
            row![
                icon(if gain == 0. { VOLUME_X } else { VOLUME_2 }).size(15),
                slider(0.0..=2.0, gain, move |value| Message::Gain(
                    id.clone(),
                    value
                ))
                .step(0.05_f32)
                .width(Fill),
                quiet(format!("{:.0}%", gain * 100.)).width(38).size(12)
            ]
            .spacing(9)
            .align_y(Alignment::Center),
        );
    } else {
        card = card.push(Space::new().height(20));
    }
    container(card)
        .padding(20)
        .width(Fill)
        .style(move |theme| {
            let c = colors(theme);
            container::Style {
                border: Border::default()
                    .rounded(16)
                    .color(if talking { c.live } else { c.line })
                    .width(if talking { 2. } else { 1. }),
                ..surface(
                    if talking {
                        c.live.scale_alpha(0.075)
                    } else {
                        c.raised
                    },
                    16.,
                )
            }
        })
        .into()
}
