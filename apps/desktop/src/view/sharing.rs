use super::*;
use crate::video::{Action, AudioMode, PAGE_SIZE, Panel, Source, SourceGroup, ViewState};
use iced::{
    Theme, color,
    widget::{Column, column, image, text_input},
};
use relay_media_server::video::{MAX_VIDEO_SUBSCRIPTIONS, SourceKind, codec::ProfilePreset};
use relay_protocol::v1::{VideoPublication, VideoSourceKind};

fn action(action: Action) -> Message {
    Message::Video(action)
}

fn label(glyph: char, title: &'static str) -> View<'static> {
    row![
        icon(glyph).size(17).width(18).height(18),
        text(title).font(MEDIUM).size(14)
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

fn badge(glyph: char) -> View<'static> {
    container(icon(glyph).size(20).style(text::primary))
        .center(40)
        .style(|theme| surface(colors(theme).selected, 13.))
        .into()
}

fn panel_style(theme: &Theme) -> container::Style {
    let c = colors(theme);
    container::Style {
        border: Border::default().rounded(16).width(1).color(c.line),
        ..surface(c.raised, 16.)
    }
}

pub(super) fn change_source(app: &App, state: &ViewState) -> View<'static> {
    if compact(app) {
        return tool(
            app,
            MONITOR_UP,
            "Change source",
            action(Action::FindSources),
            Tone::Selected,
        );
    }
    control(
        app,
        button(label(
            MONITOR_UP,
            if state.finding {
                "Finding sources…"
            } else {
                "Change source"
            },
        ))
        .padding([9, 14])
        .on_press_maybe((!state.finding).then_some(action(Action::FindSources))),
        Tone::Selected,
        Effect::Control,
    )
}

pub(super) fn unavailable(call: &crate::model::ActiveCall) -> Option<&'static str> {
    match call.status {
        _ if !cfg!(windows) => Some("Camera and screen capture require Windows."),
        "Joining" | "Waiting for peer" => {
            Some("Camera and screen sharing will be available once connected.")
        }
        "Recovering" => Some("Camera and screen sharing are paused while reconnecting."),
        _ if !call.video.available => {
            Some("Video is unavailable in this call. Check the media server connection.")
        }
        _ if call.video.finding => Some("Looking for windows, displays and cameras…"),
        _ => None,
    }
}

pub(super) fn capture_button(
    call: &crate::model::ActiveCall,
    kind: SourceKind,
    small: bool,
) -> View<'static> {
    let live = call.video.request.capture[kind.index()]
        .as_ref()
        .is_some_and(|source| source.live);
    let (glyph, title, start) = match kind {
        SourceKind::Camera => (
            VIDEO,
            if live { "Stop camera" } else { "Camera" },
            Action::FindCameras,
        ),
        SourceKind::Screen => (
            MONITOR_UP,
            if live { "Stop sharing" } else { "Share screen" },
            Action::FindSources,
        ),
    };
    let reason = if live { None } else { unavailable(call) };
    let content = if small {
        icon(glyph).size(18).width(36).height(36).into()
    } else {
        label(glyph, title)
    };
    let control = button(content)
        .padding(if small { [0, 0] } else { [9, 11] })
        .on_press_maybe(reason.is_none().then_some(action(if live {
            Action::Stop(kind)
        } else {
            start
        })))
        .style(paint(if live { Tone::Danger } else { Tone::Subtle }));
    tooltip(
        control,
        text(reason.unwrap_or(title)).size(13),
        tooltip::Position::Top,
    )
    .gap(6)
    .padding(7)
    .style(plate)
    .into()
}

pub(super) fn panel<'a>(app: &'a App, state: &'a ViewState) -> Option<View<'a>> {
    match state.panel {
        Panel::Room => None,
        Panel::Sources(group) => Some(picker(app, state, group)),
        Panel::Preview(kind) => Some(preview(app, state, kind)),
        Panel::Theater(id) => state
            .catalog
            .publications
            .iter()
            .find(|p| p.id == id && !p.local)
            .map(|p| player(app, state, p, true)),
    }
}

fn group_icon(group: SourceGroup) -> char {
    match group {
        SourceGroup::Display => MONITOR,
        SourceGroup::Window => APP_WINDOW,
        SourceGroup::Camera => VIDEO,
    }
}

fn picker<'a>(app: &App, state: &'a ViewState, selected: SourceGroup) -> View<'a> {
    let small = compact(app);
    let mut title = row![
        heading("Choose what to share", if small { 18 } else { 23 })
            .font(BOLD)
            .width(Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let toggle = control(
        app,
        button(label(
            EYE,
            if state.tiles.hidden {
                if selected == SourceGroup::Camera {
                    "Preview cameras"
                } else {
                    "Show previews"
                }
            } else {
                "Hide previews"
            },
        ))
        .padding([8, 12])
        .on_press(action(Action::ToggleThumbnails)),
        if state.tiles.hidden {
            Tone::Selected
        } else {
            Tone::Subtle
        },
        Effect::Control,
    );
    let mut below = None;
    if !state.finding
        && state.error.is_none()
        && state.sources.iter().any(|s| s.group() == selected)
    {
        if small {
            below = Some(toggle);
        } else {
            title = title.push(toggle);
        }
    }
    let title = title
        .push(tool(
            app,
            REFRESH_CW,
            "Refresh sources",
            action(Action::FindSources),
            Tone::Quiet,
        ))
        .push(tool(app, X, "Cancel", action(Action::Close), Tone::Quiet));
    let mut tabs = row![].spacing(5);
    for (group, title) in [
        (SourceGroup::Window, "Windows"),
        (SourceGroup::Display, "Displays"),
        (SourceGroup::Camera, "Cameras"),
    ] {
        let count = state.sources.iter().filter(|s| s.group() == group).count();
        let active = group == selected;
        let tab = if small {
            View::from(text(title).font(MEDIUM).size(13))
        } else {
            row![
                label(group_icon(group), title),
                text(count).font(MEDIUM).size(12)
            ]
            .align_y(Alignment::Center)
            .spacing(8)
            .into()
        };
        tabs = tabs.push(control(
            app,
            button(container(tab).center_x(Fill).center_y(34))
                .padding(0)
                .width(Fill)
                .on_press(action(Action::Browse(group))),
            if active { Tone::Selected } else { Tone::Quiet },
            Effect::Control,
        ));
    }
    let mut page = column![title, container(tabs).padding(5).style(plate)].spacing(if small {
        10
    } else {
        16
    });
    if let Some(toggle) = below {
        page = page.push(toggle);
    }
    if state.finding {
        page = page.push(quiet("Looking for windows, displays and cameras…"));
    } else if let Some(error) = &state.error {
        page = page.push(text(error).style(text::danger).size(14));
    } else {
        let kind = if selected == SourceGroup::Camera {
            SourceKind::Camera
        } else {
            SourceKind::Screen
        };
        let replacing = state.request.capture[kind.index()]
            .as_ref()
            .is_some_and(|s| s.live);
        let hint = if replacing {
            "Choosing a new source stops the current share of this type."
        } else {
            match selected {
                SourceGroup::Window => "Only the selected window will be visible.",
                SourceGroup::Display => {
                    "Everything on the selected display will be visible, including notifications."
                }
                SourceGroup::Camera => "Check your camera privately before turning it on.",
            }
        };
        page = page.push(
            row![
                icon(if replacing {
                    CIRCLE_ALERT
                } else {
                    LOCK_KEYHOLE
                })
                .size(15),
                quiet(hint).width(Fill)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
        if !state.filter.is_empty()
            || state
                .sources
                .iter()
                .filter(|s| s.group() == selected)
                .count()
                > PAGE_SIZE
        {
            page = page.push(
                text_input("Filter by name", &state.filter)
                    .icon(field_icon(SEARCH))
                    .on_input(|s| action(Action::Filter(s)))
                    .padding(10)
                    .size(14),
            );
        }
        let pages = state.matching_sources().count().div_ceil(PAGE_SIZE);
        let current = state.tiles.page;
        if pages > 1 {
            page = page.push(
                row![
                    quiet(format!("Page {} of {pages}", current + 1)).width(Fill),
                    button(icon(CHEVRON_LEFT).size(16).width(32).height(32))
                        .padding(0)
                        .style(paint(Tone::Subtle))
                        .on_press_maybe(current.checked_sub(1).map(|i| action(Action::Page(i)))),
                    button(icon(CHEVRON_RIGHT).size(16).width(32).height(32))
                        .padding(0)
                        .style(paint(Tone::Subtle))
                        .on_press_maybe(
                            (current + 1 < pages).then_some(action(Action::Page(current + 1)))
                        ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        let columns = if small {
            1
        } else if !state.tiles.hidden && app.width * 100. / f32::from(app.prefs.scale) >= 1060. {
            3
        } else {
            2
        };
        let mut list = column![].spacing(10);
        let mut line = row![].spacing(10);
        let mut total = 0usize;
        for source in state
            .matching_sources()
            .skip(current * PAGE_SIZE)
            .take(PAGE_SIZE)
        {
            let card = choice(app, source, state, total);
            total += 1;
            line = line.push(card);
            if total.is_multiple_of(columns) {
                list = list.push(line);
                line = row![].spacing(10);
            }
        }
        if !total.is_multiple_of(columns) {
            for _ in total % columns..columns {
                line = line.push(Space::new().width(Fill));
            }
            list = list.push(line);
        }
        if total == 0 {
            list = list.push(
                container(quiet(if state.filter.trim().is_empty() {
                    "No sources here. Refresh after connecting a device or opening a window."
                } else {
                    "No matching sources."
                }))
                .padding(16)
                .width(Fill)
                .style(plate),
            );
        }
        page = page.push(list);
    }
    scrollable(container(page.padding(if small { 14 } else { 24 }).max_width(970)).center_x(Fill))
        .id("video-sources")
        .direction(vertical_scroll())
        .height(Fill)
        .into()
}

fn choice(app: &App, source: &Source, state: &ViewState, index: usize) -> View<'static> {
    let name = source.name.as_str();
    let (name, detail) = match source.group() {
        SourceGroup::Camera => (name.strip_prefix("Camera · ").unwrap_or(name), "Camera"),
        SourceGroup::Display => (
            name.strip_prefix("Display · ").unwrap_or(name),
            "Entire display",
        ),
        SourceGroup::Window => (name, "Application window"),
    };
    let tint = art::avatar_color(name);
    let show = !state.tiles.hidden;
    let title = if show && name.chars().count() > 42 {
        format!("{}…", name.chars().take(41).collect::<String>())
    } else {
        name.to_owned()
    };
    let mut caption = column![heading(title, if show { 14 } else { 15 })]
        .spacing(4)
        .width(Fill);
    if !show {
        caption = caption.push(quiet(detail).size(12));
    }
    let body = row![
        container(icon(group_icon(source.group())).size(if show { 16 } else { 21 }))
            .center(if show { 30 } else { 40 })
            .style(move |theme| {
                let c = colors(theme);
                container::Style {
                    text_color: Some(c.title),
                    ..surface(tint.scale_alpha(0.24), 12.)
                }
            }),
        caption,
        icon(CHEVRON_RIGHT).size(16),
    ]
    .spacing(if show { 8 } else { 12 })
    .align_y(Alignment::Center);
    let body: View<'static> = if show {
        let shot: View<'static> = match state.tiles.images.get(index) {
            Some(Some(handle)) => image(handle.clone())
                .width(Fill)
                .height(Fill)
                .content_fit(iced::ContentFit::Contain)
                .into(),
            result => column![
                icon(group_icon(source.group()))
                    .size(21)
                    .color(color!(0xc0bfd2)),
                text(if result.is_none() {
                    "Loading preview…"
                } else {
                    "Preview unavailable"
                })
                .size(12)
                .color(color!(0xdad9e4))
            ]
            .spacing(7)
            .align_x(Alignment::Center)
            .into(),
        };
        column![
            container(shot)
                .center_x(Fill)
                .center_y(128)
                .style(|_| surface(color!(0x181821), 9.)),
            container(body).padding([0, 3])
        ]
        .spacing(9)
        .into()
    } else {
        body.into()
    };
    let card = button(body)
        .padding(if show { 9 } else { 15 })
        .width(Fill)
        .on_press(action(Action::Pick(source.clone())))
        .style(|theme, status| {
            let c = colors(theme);
            let active = status == button::Status::Hovered || status == button::Status::Pressed;
            button::Style {
                background: Some(if active { c.raised } else { c.base }.into()),
                text_color: if active { c.accent } else { c.muted },
                border: Border::default().rounded(15).width(1).color(c.line),
                ..Default::default()
            }
        });
    feedback::highlight(card.into(), app.motion_enabled(), Effect::Card)
}

fn selector(theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let c = colors(theme);
    let ink = if status == pick_list::Status::Active {
        c.line
    } else {
        c.accent
    };
    pick_list::Style {
        background: c.base.into(),
        text_color: c.title,
        placeholder_color: c.muted,
        handle_color: c.muted,
        border: Border::default().width(1).color(ink).rounded(10),
    }
}

fn preview<'a>(app: &App, state: &'a ViewState, kind: SourceKind) -> View<'a> {
    let i = kind.index();
    let Some(selection) = &state.request.capture[i] else {
        return Space::new().into();
    };
    let group = selection.source.group();
    let screen = kind == SourceKind::Screen;
    let small = compact(app);
    let title = row![
        tool(
            app,
            ARROW_LEFT,
            "Choose another source",
            action(Action::Browse(group)),
            Tone::Quiet
        ),
        heading("Preview", 21).font(BOLD).width(Fill),
        icon(LOCK_KEYHOLE).size(15).style(text::success),
        text("Only you").style(text::success).font(MEDIUM).size(13),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let preview = column![
        stage(
            state.previews[i].as_ref(),
            if small { 170.into() } else { 270.into() },
            "Opening preview…"
        ),
        row![
            icon(group_icon(group)).size(17),
            heading(&selection.source.name, 14).width(Fill)
        ]
        .spacing(9)
        .align_y(Alignment::Center),
    ]
    .spacing(12)
    .width(Fill);
    let mut options = column![heading("Video quality", 15)].spacing(8);
    for preset in ProfilePreset::ALL {
        let q = preset.quality();
        let active = state.request.preset == preset;
        let details = match preset {
            ProfilePreset::FullHdMotion => "Paired cam 30 fps".to_owned(),
            ProfilePreset::Motion => format!("Up to {} Mbps", q.bps / 1_000_000),
            _ => format!("{}p · {} fps", q.height, q.fps),
        };
        let mut body = row![
            text(preset.to_string()).size(14).font(MEDIUM).width(Fill),
            text(details).size(12)
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        body = body.push(if active {
            View::from(icon(CHECK).size(15))
        } else {
            Space::new().width(15).into()
        });
        options = options.push(control(
            app,
            button(body)
                .padding([9, 10])
                .width(Fill)
                .on_press(action(Action::Quality(preset))),
            if active { Tone::Selected } else { Tone::Menu },
            Effect::Control,
        ));
    }
    if screen {
        options = options.push(divider()).push(heading("Share audio", 15));
        for (mode, title) in [
            (AudioMode::Off, "No shared audio"),
            (AudioMode::Application, "Selected application"),
            (AudioMode::System, "System audio (excluding Relay)"),
        ] {
            if mode == AudioMode::Application && !selection.source.supports_application_audio() {
                continue;
            }
            let active = mode == selection.audio;
            let line = row![
                icon(if mode == AudioMode::Off {
                    VOLUME_X
                } else {
                    VOLUME_2
                })
                .size(15),
                text(title).font(MEDIUM).size(13).width(Fill),
                if active {
                    View::from(icon(CHECK).size(15))
                } else {
                    Space::new().width(15).into()
                }
            ]
            .spacing(7)
            .align_y(Alignment::Center);
            options = options.push(control(
                app,
                button(line)
                    .width(Fill)
                    .padding([8, 10])
                    .on_press(action(Action::Audio(mode))),
                if active { Tone::Selected } else { Tone::Menu },
                Effect::Control,
            ));
        }
    }
    let options = container(options)
        .padding(14)
        .width(if small { Fill } else { 285.into() })
        .style(panel_style);
    let body: View<'_> = if small {
        column![preview, options].spacing(14).into()
    } else {
        row![preview, options].spacing(18).into()
    };
    let confirm = button(label(
        if screen { MONITOR_UP } else { VIDEO },
        match group {
            SourceGroup::Window => "Share window",
            SourceGroup::Display => "Share display",
            SourceGroup::Camera => "Enable camera",
        },
    ))
    .padding([11, 16])
    .on_press_maybe(
        state.previews[i]
            .is_some()
            .then_some(action(Action::Confirm(kind))),
    )
    .style(send_button);
    let summary = if screen {
        selection.audio.to_string()
    } else {
        "Camera only".into()
    };
    let actions = row![
        quiet(summary).size(12).width(Fill),
        command("Cancel", action(Action::Close)),
        feedback::highlight(confirm.into(), app.motion_enabled(), Effect::Control)
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let mut content = column![title, body].spacing(18);
    if let Some(error) = &state.error {
        content = content.push(text(error).style(text::danger).size(13));
    }
    let page = column![
        scrollable(container(content).padding(iced::Padding::new(0.).right(10)))
            .direction(vertical_scroll())
            .height(Fill),
        divider(),
        actions
    ]
    .spacing(16)
    .padding(if small { 14 } else { 24 })
    .max_width(1000);
    container(page).center_x(Fill).into()
}

pub(super) fn stage<'a>(
    handle: Option<&image::Handle>,
    height: Length,
    waiting: &'static str,
) -> View<'a> {
    let content: View<'_> = if let Some(handle) = handle {
        image(handle.clone())
            .border_radius(10.)
            .width(Fill)
            .height(Fill)
            .content_fit(iced::ContentFit::Contain)
            .into()
    } else {
        column![
            icon(MONITOR).size(26).color(color!(0xb5b6c6)),
            text(waiting).size(14).color(color!(0xdedee8))
        ]
        .spacing(10)
        .align_x(Alignment::Center)
        .into()
    };
    container(content)
        .center_x(Fill)
        .center_y(height)
        .style(|_| surface(color!(0x111119), 12.))
        .into()
}

pub(super) fn stream_type(p: &VideoPublication) -> &'static str {
    if p.kind == VideoSourceKind::Camera as i32 {
        "Camera"
    } else {
        "Screen"
    }
}

fn live() -> View<'static> {
    container(
        row![
            presence(),
            text("Live").font(MEDIUM).size(12).style(text::success)
        ]
        .align_y(Alignment::Center)
        .spacing(6),
    )
    .style(|theme| surface(colors(theme).live.scale_alpha(0.10), 12.))
    .padding([4, 9])
    .into()
}

fn player<'a>(app: &App, state: &'a ViewState, p: &VideoPublication, theater: bool) -> View<'a> {
    let single = state.request.watching.len() == 1;
    let small = compact(app) || (!theater && !single);
    let frame = state.frames.get(&p.id);
    let mut header = row![
        avatar(app, &p.user_id, 30.),
        heading(app.participant_name(&p.user_id), 15).width(Fill),
        quiet(stream_type(p)),
        live()
    ]
    .spacing(9)
    .align_y(Alignment::Center);
    if !small && let Some(image::Handle::Rgba { height, .. }) = frame {
        header = header.push(quiet(format!("{height}p")).size(12));
    }
    let height = if theater {
        Fill
    } else if small {
        Length::Fixed(188.)
    } else {
        Length::Fixed(364.)
    };
    let mut controls = row![].align_y(Alignment::Center).spacing(8);
    if p.has_audio {
        let muted = state.muted_audio.contains(&p.id);
        controls = controls.push(tool(
            app,
            if muted { VOLUME_X } else { VOLUME_2 },
            if muted {
                "Unmute shared audio"
            } else {
                "Mute shared audio"
            },
            action(Action::MuteShared(p.id)),
            if muted { Tone::Danger } else { Tone::Quiet },
        ));
        if !small {
            controls = controls.push(quiet(if muted {
                "Shared audio muted"
            } else {
                "Shared audio on"
            }));
        }
    }
    if app.diagnostics
        && let Some(decoder) = state.decoders.get(&p.id)
    {
        controls = controls.push(quiet(*decoder).size(12));
    }
    controls = controls
        .push(Space::new().width(Fill))
        .push(control(
            app,
            command("Stop watching", action(Action::Watch(p.id))),
            Tone::Subtle,
            Effect::Control,
        ))
        .push(tool(
            app,
            if theater { MINIMIZE } else { MAXIMIZE },
            if theater {
                "Back to room (Esc)"
            } else {
                "Expand video"
            },
            action(if theater {
                Action::Close
            } else {
                Action::Expand(p.id)
            }),
            Tone::Selected,
        ));
    let video = stage(frame, height, "Waiting for video…");
    let mut card = if compact(app) && !theater {
        column![header, controls, video]
    } else {
        column![header, video, controls]
    }
    .width(Fill)
    .spacing(10);
    if theater {
        if let Some(error) = &state.error {
            card = card.push(text(error).size(13).style(text::danger));
        }
        container(card.height(Fill))
            .padding(14)
            .width(Fill)
            .height(Fill)
            .into()
    } else {
        container(card)
            .padding(12)
            .width(Fill)
            .style(panel_style)
            .into()
    }
}

fn invitation(app: &App, p: &VideoPublication, full: bool) -> View<'static> {
    let info = if p.has_audio {
        "Screen with audio"
    } else {
        stream_type(p)
    };
    let watch = button(label(PLAY, "Watch"))
        .padding([8, 13])
        .on_press_maybe((!full).then_some(action(Action::Watch(p.id))))
        .style(send_button);
    container(
        row![
            avatar(app, &p.user_id, 36.),
            column![
                heading(app.participant_name(&p.user_id), 15),
                quiet(info).size(12)
            ]
            .width(Fill)
            .spacing(3),
            feedback::highlight(watch.into(), app.motion_enabled(), Effect::Control)
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding(13)
    .width(Fill)
    .style(panel_style)
    .into()
}

pub(super) fn streams<'a>(
    app: &App,
    state: &'a ViewState,
    mut content: Column<'a, Message>,
) -> Column<'a, Message> {
    if let Some(error) = &state.error {
        content = content.push(text(error).size(14).style(text::danger));
    }
    let watching = &state.request.watching;
    let publications = &state.catalog.publications;
    let mut grid = row![].spacing(12);
    let mut count = 0;
    for id in watching {
        if let Some(p) = publications.iter().find(|p| p.id == *id && !p.local) {
            grid = grid.push(player(app, state, p, false));
            count += 1;
            if compact(app) || count == 2 {
                content = content.push(grid);
                grid = row![].spacing(12);
                count = 0;
            }
        }
    }
    if count > 0 {
        if watching.len() > 1 {
            grid = grid.push(Space::new().width(Fill));
        }
        content = content.push(grid);
    }
    for kind in SourceKind::ALL {
        let i = kind.index();
        if let Some(selection) = &state.request.capture[i]
            && selection.live
        {
            let mut details = column![heading(&selection.source.name, 14), quiet(&state.status[i])]
                .spacing(4)
                .width(Fill);
            if kind == SourceKind::Screen {
                details = details.push(quiet(selection.audio.to_string()).size(12));
            }
            if app.diagnostics && !state.metrics[i].is_empty() {
                details = details.push(quiet(&state.metrics[i]).size(12));
            }
            let mut line = row![
                badge(if kind == SourceKind::Screen {
                    MONITOR_UP
                } else {
                    VIDEO
                }),
                details
            ]
            .spacing(12)
            .align_y(Alignment::Center);
            if let Some(p) = publications
                .iter()
                .find(|p| p.local && p.kind == kind.wire() as i32)
            {
                line = line
                    .push(icon(EYE).size(16))
                    .push(quiet(p.viewers.to_string()));
            }
            let quality = pick_list(ProfilePreset::ALL, Some(state.request.preset), |preset| {
                action(Action::Quality(preset))
            })
            .text_size(13)
            .padding(8)
            .style(selector);
            let local: View<'_> = if compact(app) {
                column![line, quality.width(Fill)].spacing(9).into()
            } else {
                line.push(quality).into()
            };
            content = content.push(container(local).width(Fill).padding(14).style(panel_style));
        }
    }
    let mut others = publications
        .iter()
        .filter(|p| !p.local && !watching.contains(&p.id))
        .peekable();
    if others.peek().is_some() {
        let full = watching.len() >= MAX_VIDEO_SUBSCRIPTIONS;
        content = content.push(
            row![
                icon(VIDEO).size(18).style(text::primary),
                heading("Live now", 17).width(Fill),
                quiet(if full { "Viewing limit reached" } else { "" }).size(12)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
        while let Some(p) = others.next() {
            let mut pair = row![invitation(app, p, full)].spacing(12);
            if !compact(app)
                && let Some(other) = others.next()
            {
                pair = pair.push(invitation(app, other, full));
            }
            content = content.push(pair);
        }
    }
    content
}
