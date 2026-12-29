use super::*;
use crate::model::ActiveCall;
use iced::widget::{column, progress_bar};
use iced::{Color, Theme, color};
use relay_media_server::video::SourceKind;

use crate::video::Action as Video;
use crate::voice_shortcuts::Action as Shortcut;

fn shortcut_hint(app: &App, action: Shortcut, label: &str) -> String {
    let shortcut = &app.prefs.voice_shortcuts.get(action).shortcut;
    if shortcut.is_empty() {
        label.into()
    } else {
        let keys = shortcut
            .split('+')
            .map(crate::voice_shortcuts::keycap)
            .collect::<Vec<_>>();
        format!("{label} ({})", keys.join("+"))
    }
}

pub(crate) fn audio_badges(call: &ActiveCall, id: &str, local: bool) -> [Option<char>; 3] {
    let (muted, deafened) = if local {
        (call.muted, call.deafened)
    } else {
        let state = call.audio_states.get(id).copied().unwrap_or_default();
        (state.muted, state.deafened)
    };
    [
        muted.then_some(MIC_OFF),
        deafened.then_some(HEADPHONE_OFF),
        (!local && call.gains.get(id) == Some(&0.)).then_some(VOLUME_X),
    ]
}

pub(super) fn badge(glyph: char, size: u32) -> View<'static> {
    let hint = match glyph {
        MIC_OFF => "Muted",
        HEADPHONE_OFF => "Deafened",
        _ => "Muted for you",
    };
    tooltip(
        icon(glyph).size(size).style(text::danger),
        text(hint).size(13),
        tooltip::Position::Top,
    )
    .gap(6)
    .padding(7)
    .style(plate)
    .into()
}

fn mic_status(app: &App, call: &ActiveCall) -> &'static str {
    if !call.microphone {
        "Listening only"
    } else if call.audio.waiting_for_input {
        "Waiting for microphone"
    } else if call.audio.input.is_none() {
        "Opening microphone"
    } else if call.local_speaking() {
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
    let small = compact(app);
    let info = control(
        app,
        button(
            row![
                container(
                    icon(if connected { AUDIO_LINES } else { ACTIVITY })
                        .size(21)
                        .style(if connected {
                            text::success
                        } else {
                            text::primary
                        })
                )
                .center(if small { 32 } else { 40 })
                .style(move |theme| {
                    let c = colors(theme);
                    surface(
                        if connected { c.live } else { c.accent }.scale_alpha(0.11),
                        14.,
                    )
                }),
                column![
                    heading(name, 15).wrapping(text::Wrapping::None),
                    quiet(if call.muted || call.deafened {
                        call.status.to_owned()
                    } else if small {
                        mic_status(app, call).to_owned()
                    } else {
                        format!("{} · {}", call.status, mic_status(app, call))
                    })
                    .size(12)
                ]
                .spacing(2)
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([4, 5])
        .on_press(Message::Pane(Pane::Voice)),
        Tone::Quiet,
        Effect::Control,
    );
    let mic = if call.microphone {
        "Mic off"
    } else {
        "Enable mic"
    };
    let capture = button(
        container(
            row![
                icon(if call.microphone { MIC_OFF } else { MIC })
                    .size(18)
                    .width(20)
                    .height(20),
                text(mic).size(14).font(MEDIUM)
            ]
            .spacing(7)
            .align_y(Alignment::Center),
        )
        .center_x(if small { 112 } else { 124 })
        .center_y(38),
    )
    .padding(0)
    .on_press(Message::Mic);
    let mut controls = row![
        if call.microphone {
            control(app, capture, Tone::Live, Effect::Control)
        } else {
            feedback::highlight(
                capture.style(send_button).into(),
                app.motion_enabled(),
                Effect::Control,
            )
        },
        tool(
            app,
            if call.muted { MIC_OFF } else { MIC },
            shortcut_hint(
                app,
                Shortcut::Mute,
                if call.muted { "Unmute" } else { "Mute" }
            ),
            Message::Mute,
            if call.muted {
                Tone::Danger
            } else {
                Tone::Subtle
            }
        ),
        tool(
            app,
            if call.deafened {
                HEADPHONE_OFF
            } else {
                HEADPHONES
            },
            shortcut_hint(
                app,
                Shortcut::Deafen,
                if call.deafened { "Undeafen" } else { "Deafen" }
            ),
            Message::Deafen,
            if call.deafened {
                Tone::Danger
            } else {
                Tone::Subtle
            }
        ),
        tool(
            app,
            KEYBOARD,
            shortcut_hint(
                app,
                Shortcut::PushToTalk,
                if app.prefs.push_to_talk {
                    "Disable push-to-talk"
                } else {
                    "Enable push-to-talk"
                }
            ),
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
    if !small && app.prefs.push_to_talk {
        controls = controls.push(quiet(format!("PTT · {}", app.prefs.shortcut)).font(MEDIUM));
    }
    controls = controls.push(tool(
        app,
        SETTINGS_2,
        "Audio settings",
        Message::Pane(Pane::Preferences),
        Tone::Quiet,
    ));
    let controls = container(context::area(controls, MenuTarget::Audio))
        .padding([6, 7])
        .style(|theme| {
            let c = colors(theme);
            container::Style {
                border: Border::default().rounded(18).width(1).color(c.line),
                ..surface(c.base, 18.)
            }
        });
    let leave = if small {
        tool(
            app,
            PHONE_OFF,
            shortcut_hint(app, Shortcut::Disconnect, "Leave voice room"),
            Message::Leave,
            Tone::Danger,
        )
    } else {
        let button = button(
            container(
                row![
                    icon(PHONE_OFF).size(18).width(20).height(20),
                    text("Leave").size(14).font(MEDIUM)
                ]
                .spacing(9)
                .align_y(Alignment::Center),
            )
            .center_y(40),
        )
        .padding([0, 18])
        .on_press(Message::Leave)
        .style(|_, state| button::Style {
            background: Some(
                match state {
                    button::Status::Hovered => color!(0xb82342),
                    button::Status::Pressed => color!(0x9c1b37),
                    _ => color!(0xcd324c),
                }
                .into(),
            ),
            text_color: Color::WHITE,
            border: Border::default().rounded(14),
            ..Default::default()
        });
        feedback::highlight(button.into(), app.motion_enabled(), Effect::Control)
    };
    let bar = row![
        container(info).width(Fill),
        controls,
        container(leave).align_right(if small { Length::Shrink } else { Fill })
    ]
    .spacing(if small { 7 } else { 14 })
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
        .padding(if small { [6, 8] } else { [12, 22] })
        .width(Fill)
        .style(|theme| surface(colors(theme).sidebar, 0.))
        .into()
}

pub(super) fn notice(app: &App) -> Option<View<'static>> {
    let call = app.call.as_ref()?;
    let change = call.presence_change.as_ref()?;
    if change.at.elapsed() >= transition::NOTICE_DURATION {
        return None;
    }
    let mut departed = change.left(&call.roster);
    let first = departed.next();
    let left = usize::from(first.is_some()) + departed.count();
    let (id, label) = match (change.joined.as_slice(), left, first) {
        ([id], 0, _) => (Some(id), format!("{} joined", app.participant_name(id))),
        ([], 1, Some(id)) => (Some(id), format!("{} left", app.participant_name(id))),
        (joined, 0, _) => (None, format!("{} joined", joined.len())),
        ([], left, _) => (None, format!("{left} left")),
        (joined, left, _) => (None, format!("{} joined · {left} left", joined.len())),
    };
    let mut content = row![].spacing(7).align_y(Alignment::Center);
    if let Some(id) = id {
        content = content.push(avatar(app, id, 21.));
    }
    let joined = left == 0;
    let notice = container(content.push(text(label).font(MEDIUM).size(13)))
        .max_width(if compact(app) { 145 } else { 245 })
        .padding([4, 10])
        .style(move |theme| {
            let c = colors(theme);
            let tint = if joined { c.live } else { c.muted };
            container::Style {
                text_color: Some(tint),
                ..surface(tint.scale_alpha(0.10), 16.)
            }
        });
    Some(feedback::highlight(
        notice.into(),
        app.motion_enabled(),
        Effect::Notice(change.at),
    ))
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
    if let Some(panel) = sharing::panel(app, &call.video) {
        return panel;
    }
    let own = account.profile.user.id.to_string();
    let sources = call.participants();
    let mut cards = vec![participant(
        app,
        call,
        &own,
        account
            .profile
            .user
            .display_name
            .as_ref()
            .unwrap_or(&account.profile.user.username)
            .clone(),
        Seat::Local,
    )];
    for id in sources.iter().filter(|id| **id != own) {
        let gain = call.gains.get(id).copied().unwrap_or(1.);
        let card = participant(app, call, id, app.participant_name(id), Seat::Remote(gain));
        let card = feedback::highlight(card, app.motion_enabled(), Effect::Card);
        let Ok(uid) = uuid::Uuid::parse_str(id) else {
            cards.push(card);
            continue;
        };
        let card = if app.members.iter().any(|m| m.user_id == uid) {
            context::area(card, MenuTarget::Member(uid))
        } else {
            card
        };
        let joined = call
            .presence_change
            .as_ref()
            .filter(|change| change.joined.contains(id))
            .map(|change| change.at);
        cards.push(feedback::highlight(
            card,
            app.motion_enabled(),
            Effect::Participant { id: uid, joined },
        ));
    }
    let count = cards.len();
    if app.motion_enabled()
        && let Some(change) = &call.presence_change
        && change.at.elapsed() < transition::ROOM_EXIT
    {
        // Hold the previous slots only for the fade. Departures have no menu or slider.
        for (index, id) in change.previous.iter().filter(|id| **id != own).enumerate() {
            if !sources.contains(id) {
                let card = participant(app, call, id, app.participant_name(id), Seat::Departed);
                cards.insert(
                    (index + 1).min(cards.len()),
                    feedback::highlight(card, true, Effect::Departure(change.at)),
                );
            }
        }
    }
    let columns = if compact(app) || cards.len() == 1 {
        1
    } else if app.width * 100. / f32::from(app.prefs.scale) >= 1100. && cards.len() >= 3 {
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

    let connected = call.status == "Connected";
    let mut connection = row![
        icon(ACTIVITY).size(15),
        text(call.status).size(13).font(MEDIUM)
    ]
    .spacing(7)
    .align_y(Alignment::Center);
    if !compact(app) && connected && call.network.ice_rtt_ms.is_some() {
        connection = connection.push(text(format!("·  {rtt} RTT")).size(12));
    }
    let mut content = column![]
        .spacing(16)
        .padding(if compact(app) { 14 } else { 22 });
    if call.video.available {
        content = sharing::streams(app, &call.video, content);
    }
    content = content
        .push(
            row![
                heading("In the room", 19),
                container(quiet(count.to_string()).font(MEDIUM))
                    .padding([3, 9])
                    .style(|theme| surface(colors(theme).hover, 12.)),
                Space::new().width(Fill),
                container(connection).padding([6, 11]).style(move |theme| {
                    let c = colors(theme);
                    let ink = if connected { c.live } else { c.accent };
                    container::Style {
                        text_color: Some(ink),
                        ..surface(ink.scale_alpha(0.09), 16.)
                    }
                })
            ]
            .spacing(9)
            .align_y(Alignment::Center),
        )
        .push(peers);
    if count == 1 && call.status == "Connected" {
        content = content.push(quiet(
            "You’re the first here. Others can join from Voice rooms.",
        ));
    }
    if call.audio.waiting_for_output {
        content = content.push(
            text("Waiting for selected speaker or headset")
                .size(14)
                .style(text::danger),
        );
    }
    if app.diagnostics {
        content = content.push(section(diagnostics.into()));
    }
    scrollable(container(content.max_width(1000)).center_x(Fill))
        .id("voice-room")
        .direction(vertical_scroll())
        .height(Fill)
        .into()
}

#[derive(Clone, Copy, PartialEq)]
enum Seat {
    Local,
    Remote(f32),
    Departed,
}

fn participant(app: &App, call: &ActiveCall, id: &str, name: String, seat: Seat) -> View<'static> {
    let local = seat == Seat::Local;
    let talking = match seat {
        Seat::Local => call.local_speaking(),
        Seat::Remote(_) => call.audible(id),
        Seat::Departed => false,
    };
    let status = match seat {
        Seat::Local => mic_status(app, call),
        Seat::Departed => "Left the room",
        Seat::Remote(_) if talking => "Speaking",
        Seat::Remote(_) => "Listening",
    };
    let mut title = row![heading(name, 16).wrapping(text::Wrapping::None)]
        .align_y(Alignment::Center)
        .spacing(7);
    if local {
        title = title.push(
            container(text("You").font(MEDIUM).size(11).style(text::primary))
                .padding([2, 7])
                .style(|theme| surface(colors(theme).selected, 9.)),
        );
    }
    let portrait = identity::portrait(app, id, 76.).map_or_else(
        || art::speaker(id, talking, !app.motion_enabled()),
        |image| container(image).center_x(174).center_y(94).into(),
    );
    let badges = audio_badges(call, id, local);
    let has_badges = seat != Seat::Departed && badges.iter().any(Option::is_some);
    let portrait = if has_badges {
        let mut icons = row![].spacing(6).align_y(Alignment::Center);
        for glyph in badges.into_iter().flatten() {
            icons = icons.push(badge(glyph, 17));
        }
        let pill = container(icons).padding([3, 7]).style(|theme| {
            let c = colors(theme);
            container::Style {
                background: Some(c.base.into()),
                border: Border::default()
                    .rounded(16)
                    .width(1.)
                    .color(c.danger.scale_alpha(0.35)),
                ..Default::default()
            }
        });
        iced::widget::stack![
            portrait,
            container(pill)
                .padding(iced::Padding::default().right(33.).bottom(3.))
                .align_right(Fill)
                .align_bottom(Fill)
        ]
        .into()
    } else {
        portrait
    };
    let state: View = if has_badges {
        Space::new().height(16).into()
    } else {
        text(status)
            .font(MEDIUM)
            .size(13)
            .style(move |theme| {
                let c = colors(theme);
                text::Style {
                    color: Some(if talking { c.live } else { c.muted }),
                }
            })
            .into()
    };
    let footer = if let Seat::Remote(gain) = seat {
        let id = id.to_owned();
        View::from(
            row![
                icon(if gain == 0. { VOLUME_X } else { VOLUME_2 }).size(16),
                slider(0.0..=2.0, gain, move |value| Message::Gain(
                    id.clone(),
                    value
                ))
                .step(0.05_f32)
                .default(1.0_f32)
                .height(20)
                .width(Fill)
                .style(volume_style),
                quiet(format!("{:.0}%", gain * 100.))
                    .align_x(Alignment::End)
                    .width(38)
                    .size(12)
            ]
            .spacing(9)
            .align_y(Alignment::Center),
        )
    } else if seat == Seat::Departed || (has_badges && !call.microphone) {
        Space::new().into()
    } else if call.microphone {
        row![
            icon(MIC).size(15),
            quiet("Input").size(12),
            progress_bar(0.0..=1.0, call.audio.input_peak.clamp(0., 1.))
                .girth(5)
                .style(|theme| {
                    let c = colors(theme);
                    progress_bar::Style {
                        background: c.line.into(),
                        bar: c.live.into(),
                        border: Border::default().rounded(3),
                    }
                })
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    } else {
        row![icon(MIC_OFF).size(15), quiet("Microphone off").size(12)]
            .spacing(7)
            .align_y(Alignment::Center)
            .into()
    };
    let card = column![
        portrait,
        title,
        state,
        Space::new().height(3),
        container(footer).center_x(Fill).center_y(30)
    ]
    .spacing(4)
    .align_x(Alignment::Center)
    .width(Fill);
    let tint = art::avatar_color(id);
    let card = container(card)
        .padding([12, 18])
        .width(Fill)
        .style(move |theme| {
            let c = colors(theme);
            let amount = 0.14;
            let mix = |base, color| base + (color - base) * amount;
            let top = Color::from_rgb(
                mix(c.raised.r, tint.r),
                mix(c.raised.g, tint.g),
                mix(c.raised.b, tint.b),
            );
            let gradient = iced::gradient::Linear::new(iced::Radians::PI)
                .add_stop(0., top)
                .add_stop(1., c.raised);
            container::Style {
                background: Some(gradient.into()),
                border: Border::default().rounded(16).color(c.line).width(1.),
                ..Default::default()
            }
        });
    feedback::highlight(card.into(), app.motion_enabled(), Effect::Speaking(talking))
}

fn volume_style(theme: &Theme, status: slider::Status) -> slider::Style {
    let c = colors(theme);
    let mut style = slider::default(theme, status).with_circular_handle(5.);
    let ink = if status == slider::Status::Active {
        c.muted
    } else {
        c.accent
    };
    style.rail.backgrounds = (ink.into(), c.line.into());
    style.rail.width = 3.;
    style.handle.background = c.base.into();
    style.handle.border_color = ink;
    style.handle.border_width = 2.;
    style
}
