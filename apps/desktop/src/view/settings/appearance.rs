use super::*;
use iced::widget::column;

pub(super) fn page(app: &App) -> View<'static> {
    let scale = app.prefs.scale;
    let themes: View = if app.width * 100. / f32::from(scale) < 690. {
        column![theme_choice(app, false), theme_choice(app, true)]
            .spacing(12)
            .into()
    } else {
        row![theme_choice(app, false), theme_choice(app, true)]
            .spacing(16)
            .into()
    };
    column![
        intro(
            "Appearance",
            "Preview a conversation in each theme. Select one to apply it immediately."
        ),
        themes,
        divider(),
        column![
            row![
                heading("Interface scale", 17).width(Fill),
                text(format!("{scale}%"))
                    .size(15)
                    .font(iced::Font::MONOSPACE),
                command("Reset", Message::Pref(Pref::Scale(100)))
                    .style(paint(Tone::Link))
                    .padding([5, 10])
            ]
            .align_y(Alignment::Center)
            .spacing(12),
            slider(85..=135, scale, |value| Message::Pref(Pref::Scale(value)))
                .step(5u16)
                .default(100u16),
            row![quiet("85%").width(Fill), quiet("135%")],
        ]
        .spacing(8),
        divider(),
        switch(
            "Reduce motion",
            "Keep banners still and skip animated transitions throughout Relay.",
            app.prefs.reduce_motion,
            Some(Pref::ReduceMotion)
        )
    ]
    .spacing(20)
    .into()
}

fn theme_choice(app: &App, dark: bool) -> View<'static> {
    let selected = dark == app.prefs.dark;
    let c = if dark { NIGHT } else { DAY };
    let (name, mode) = if dark {
        ("Dusk", "Dark")
    } else {
        ("Dawn", "Light")
    };
    let message = |value: &'static str, own: bool| {
        container(
            text(value)
                .size(13)
                .color(if own { c.accent } else { c.body }),
        )
        .padding([7, 11])
        .style(move |_| surface(if own { c.selected } else { c.hover }, 12.))
    };
    let chat = column![
        row![
            icon(HASH).size(14).color(c.muted),
            text("game-night").font(MEDIUM).size(13).color(c.title)
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        row![art::avatar("Luna", 26.), message("One more round?", false)]
            .spacing(7)
            .align_y(Alignment::End),
        container(message("I’m in!", true)).align_right(Fill)
    ]
    .spacing(10);
    let mut label = row![heading(name, 16), quiet(mode).width(Fill)]
        .spacing(9)
        .align_y(Alignment::Center);
    if selected {
        label = label.push(
            row![icon(CHECK).size(16), text("Selected").size(13).font(MEDIUM)]
                .spacing(4)
                .align_y(Alignment::Center),
        );
    }
    button(
        column![
            container(chat)
                .padding(16)
                .width(Fill)
                .style(move |_| surface(c.base, 10.)),
            container(label).padding([9, 10])
        ]
        .spacing(4),
    )
    .width(Fill)
    .padding(5)
    .style(move |theme, status| {
        let ui = colors(theme);
        let active = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(if selected { ui.selected } else { ui.raised }.into()),
            border: Border::default()
                .rounded(15)
                .width(if selected { 2. } else { 1. })
                .color(if selected {
                    iced::color!(0xed8957)
                } else if active {
                    ui.muted
                } else {
                    ui.line
                }),
            text_color: ui.accent,
            ..Default::default()
        }
    })
    .on_press(Message::Pref(Pref::Dark(dark)))
    .into()
}

#[cfg(windows)]
pub(super) fn overlay(app: &App) -> View<'static> {
    use crate::overlay::Corner;
    let prefs = &app.prefs.overlay;
    let mut options = column![switch(
        "Show participants over games",
        "See who’s speaking in windowed or borderless games.",
        prefs.enabled,
        Some(Pref::OverlayEnabled)
    )]
    .width(Fill)
    .spacing(17);
    if prefs.enabled {
        options = options
            .push(
                column![
                    heading("Screen corner", 14),
                    pick_list(Corner::ALL, Some(prefs.corner), |corner| Message::Pref(
                        Pref::OverlayCorner(corner)
                    ))
                    .style(selector_style)
                    .padding(9)
                    .text_size(15)
                    .width(Fill)
                ]
                .spacing(7),
            )
            .push(switch(
                "Show participant cameras",
                "Include up to two shared cameras.",
                prefs.cameras,
                Some(Pref::OverlayCameras),
            ));
    }
    let layout: View = if compact(app) {
        column![options, container(overlay_preview(prefs)).center_x(Fill)]
            .spacing(16)
            .into()
    } else {
        row![options, overlay_preview(prefs)]
            .align_y(Alignment::Center)
            .spacing(30)
            .into()
    };
    column![heading("Game overlay", 19), layout]
        .spacing(17)
        .into()
}

#[cfg(windows)]
fn overlay_preview(prefs: &crate::overlay::OverlayPreferences) -> View<'static> {
    use crate::overlay::Corner;
    use iced::widget::stack;
    let right = matches!(prefs.corner, Corner::TopRight | Corner::BottomRight);
    let top = matches!(prefs.corner, Corner::TopRight | Corner::TopLeft);
    let speaker = |label: &'static str, voice| {
        let person = row![
            art::avatar(label, 16.),
            text(label).size(11).font(MEDIUM).color(NIGHT.title)
        ]
        .align_y(Alignment::Center)
        .spacing(5);
        if voice {
            person.push(icon(AUDIO_LINES).size(12).color(NIGHT.live))
        } else {
            person
                .push(icon(MIC_OFF).size(12).color(NIGHT.danger))
                .push(icon(HEADPHONE_OFF).size(12).color(NIGHT.danger))
        }
    };
    let mut people = column![speaker("Luna", true), speaker("Mira", false)].spacing(5);
    if prefs.cameras && prefs.enabled {
        people = people.push(
            row![
                icon(VIDEO).size(12).color(NIGHT.title),
                text("Cameras").size(11).color(NIGHT.title)
            ]
            .spacing(4),
        );
    }
    let badge = container(people)
        .padding(7)
        .style(|_| surface(NIGHT.sidebar.scale_alpha(0.88), 8.));
    let screen = stack![
        container(landscape(false)).width(226).height(127),
        container(badge)
            .padding(10)
            .align_x(if right {
                Alignment::End
            } else {
                Alignment::Start
            })
            .align_y(if top {
                Alignment::Start
            } else {
                Alignment::End
            })
            .width(Fill)
            .height(Fill)
    ];
    column![
        container(screen)
            .padding(4)
            .style(|_| surface(NIGHT.sidebar, 12.)),
        quiet(if prefs.enabled {
            "Position preview"
        } else {
            "Preview · Overlay off"
        })
        .size(12)
    ]
    .align_x(Alignment::Center)
    .spacing(6)
    .into()
}
