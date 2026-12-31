mod interaction;
mod playback;
use playback::{Shape, visual};

use super::*;
use crate::cache::ProfileSetup;
use crate::model::identity::{Editor, Event, Target, Upload};
use crate::model::thumbnail::Crop;
use iced::widget::{column, image, stack};
use uuid::Uuid;

pub(super) fn banner(app: &App, id: Option<Uuid>, direct: bool) -> View<'static> {
    visual(app, id, None, Shape::Banner, direct).unwrap_or_else(|| landscape(false))
}

pub(super) fn peer(app: &App, id: Uuid, key: Option<Uuid>) -> View<'static> {
    visual(app, key, None, Shape::Portrait(58.), true)
        .unwrap_or_else(|| art::avatar(&id.to_string(), 58.))
}

pub(super) fn portrait(app: &App, id: &str, size: f32) -> Option<View<'static>> {
    let uid = Uuid::parse_str(id).ok()?;
    let user = &app.account.as_ref()?.profile.user;
    let key = if uid == user.id {
        user.picture_id
    } else {
        app.member_by_id(uid)?.picture_id
    }?;
    visual(app, Some(key), None, Shape::Portrait(size), false)
}

pub(super) fn avatar(app: &App, id: &str, size: f32) -> View<'static> {
    portrait(app, id, size).unwrap_or_else(|| art::avatar(id, size))
}

pub(super) fn community_icon(app: &App, key: Option<Uuid>, size: f32) -> View<'static> {
    visual(app, key, None, Shape::Icon(size), false)
        .unwrap_or_else(|| icon(GLOBE).size(size * 0.8).width(size).height(size).into())
}

pub(super) fn setup(app: &App) -> View<'static> {
    let header = row![
        logo(app),
        Space::new().width(Fill),
        button(text("Sign out"))
            .padding([8, 12])
            .style(paint(Tone::Quiet))
            .on_press_maybe((!app.pictures.profile.saving).then_some(Message::Logout))
    ]
    .align_y(Alignment::Center);
    let mut page = column![header].width(Fill).spacing(16);
    if let Some(error) = &app.error {
        page = page.push(super::banner(app, error.clone(), None));
    } else if !app.account.as_ref().is_some_and(|account| account.verified) {
        page = page.push(quiet("Connecting to your server…"));
    }
    page = page.push(editor(app, Target::Profile));
    scrollable(container(container(page).padding([24, 28]).max_width(1016)).center_x(Fill))
        .direction(vertical_scroll())
        .height(Fill)
        .into()
}

pub(super) fn editor(app: &App, target: Target) -> View<'static> {
    let personal = target == Target::Profile;
    let setup = app.profile_setup().filter(|_| personal);
    let (draft, id, name, detail, key, banner_key) = match target {
        Target::Profile => {
            let Some(account) = &app.account else {
                return Space::new().into();
            };
            let user = &account.profile.user;
            (
                &app.pictures.profile,
                user.id,
                &user.username,
                &user.display_name,
                user.picture_id,
                user.banner_id,
            )
        }
        Target::Community(id) => {
            let Some(c) = app.selected_community() else {
                return Space::new().into();
            };
            (
                &app.pictures.community,
                id,
                &c.name,
                &c.description,
                c.picture_id,
                c.banner_id,
            )
        }
    };
    let name = draft.name.as_deref().unwrap_or_else(|| {
        if setup == Some(ProfileSetup::ChooseUsername) {
            ""
        } else {
            name
        }
    });
    let detail = draft.detail.as_deref().or(detail.as_deref()).unwrap_or("");
    let enabled = !draft.saving && !draft.preparing();
    let event = move |action| Message::Identity(target, action);
    let validation = draft.validation(target).or_else(|| {
        (setup == Some(ProfileSetup::ChooseUsername)
            && ProfileSetup::provisional_username(name.trim()))
        .then_some("Choose a username different from the one assigned during registration.")
    });
    let save = (draft.can_save(target, setup) && app.account.as_ref().is_some_and(|a| a.verified))
        .then(|| event(Event::Save));
    let preview = |size, direct| {
        let shape = if personal {
            Shape::Portrait(size)
        } else {
            Shape::Icon(size)
        };
        visual(app, key, Some(&draft.portrait), shape, direct).unwrap_or_else(|| {
            if personal {
                art::avatar(&id.to_string(), size)
            } else if !direct {
                community_icon(app, None, size)
            } else {
                container(community_icon(app, None, size * 0.6))
                    .center(size)
                    .style(|theme| surface(colors(theme).selected, 20.))
                    .into()
            }
        })
    };
    let wide = app.width * 100. / f32::from(app.prefs.scale) >= 980.;
    let active_key = if draft.wide { banner_key } else { key };
    let has_picture =
        (active_key.is_some() && !draft.active().removed) || draft.active().image.is_some();
    let pick = draft.can_switch().then(|| event(Event::Select(None)));
    let size = if wide { 108. } else { 84. };
    let face_action = if draft.wide {
        draft.can_switch().then(|| event(Event::Slot(false)))
    } else {
        pick.clone()
    };
    let face = portrait_control(app, draft, target, preview(size, true), size, face_action);
    let mini = preview(if personal { 34. } else { 26. }, false);
    let art = visual(app, banner_key, Some(&draft.banner), Shape::Banner, true)
        .unwrap_or_else(|| landscape(wide && app.motion_enabled() && !app.pictures.paused));
    let cover = button(art)
        .padding(0)
        .width(Fill)
        .height(Fill)
        .style(button::text)
        .on_press_maybe(draft.can_switch().then(|| {
            event(if draft.wide {
                Event::Select(None)
            } else {
                Event::Slot(true)
            })
        }))
        .into();
    let card = preview_card(app, target, (name, detail), (face, mini, cover), wide);
    let mut form = column![upload_area(app, target, draft, pick, has_picture),]
        .spacing(if wide { 19 } else { 12 })
        .width(Fill);
    if draft.active().image.is_some() {
        form = form.push(crop_controls(target, draft, enabled));
    }
    form = form.push(fields(
        target,
        name,
        detail,
        enabled,
        save.clone(),
        draft.name.is_some() && setup.is_none(),
        setup.is_some(),
    ));
    if let Some(error) = validation.or(draft.error.as_deref()) {
        form = form.push(
            row![
                icon(CIRCLE_ALERT).style(text::danger),
                text(error.to_owned()).size(13).style(text::danger)
            ]
            .spacing(7),
        );
    }
    let layout: View = if wide {
        row![form, container(card).width(298)].spacing(36).into()
    } else {
        column![card, form].spacing(16).into()
    };
    let title = if setup.is_some() {
        "Set up your profile"
    } else if personal {
        "Edit profile"
    } else {
        "Community identity"
    };
    column![
        setup.map(|_| divider()),
        heading(title, if setup.is_some() { 22 } else { 26 }).font(BOLD),
        setup.map(|_| quiet("Your display name, photo and banner are optional.")),
        layout,
        divider(),
        footer(app, target, draft, enabled, save, setup.is_some())
    ]
    .spacing(if wide { 22 } else { 12 })
    .into()
}

fn upload_area(
    app: &App,
    target: Target,
    draft: &Editor,
    pick: Option<Message>,
    has_picture: bool,
) -> View<'static> {
    let personal = target == Target::Profile;
    let hovering = app.pictures.hovering && pick.is_some();
    let switch = |wide, label: &str| {
        control(
            app,
            button(text(label.to_owned()).font(MEDIUM).size(14))
                .padding([6, 10])
                .on_press_maybe(
                    draft
                        .can_switch()
                        .then(|| Message::Identity(target, Event::Slot(wide))),
                ),
            if wide == draft.wide {
                Tone::Selected
            } else {
                Tone::Quiet
            },
            Effect::Control,
        )
    };
    let mut title = row![
        switch(false, if personal { "Photo" } else { "Icon" }),
        switch(true, "Banner"),
        Space::new().width(Fill)
    ]
    .align_y(Alignment::Center)
    .spacing(4);
    if draft.wide && draft.banner.image.is_some() {
        title = title.push(
            button(text("Replace").size(13))
                .padding([4, 6])
                .on_press_maybe(pick.clone())
                .style(paint(Tone::Link)),
        );
    }
    if has_picture {
        title = title.push(control(
            app,
            button(
                row![icon(TRASH).size(14), text("Remove").size(13)]
                    .spacing(6)
                    .align_y(Alignment::Center),
            )
            .padding([3, 5])
            .on_press_maybe(
                pick.as_ref()
                    .map(|_| Message::Identity(target, Event::Remove)),
            ),
            Tone::Quiet,
            Effect::Control,
        ));
    }
    if draft.wide
        && let (Some(thumb), Some(dims)) = (&draft.banner.image, draft.crop_dimensions())
        && !hovering
    {
        let mut crop = stack![image(thumb.preview.clone()).width(300).height(100)];
        if !draft.saving && !draft.loading && draft.pan_axes() != (false, false) {
            crop = crop.push(interaction::handle(target, draft.banner.crop, dims));
        }
        return column![
            title,
            container(crop)
                .center_x(Fill)
                .padding(6)
                .style(|theme| surface(colors(theme).sidebar, 10.))
        ]
        .spacing(8)
        .into();
    }
    let label = if draft.preparing() {
        "Opening file…"
    } else if hovering {
        "Drop to preview"
    } else if has_picture {
        "Replace file"
    } else if draft.wide {
        "Upload banner"
    } else if personal {
        "Upload photo"
    } else {
        "Upload icon"
    };
    let caption = row![
        text(label).font(MEDIUM).size(15).style(text::primary),
        (!draft.preparing() && !hovering).then(|| quiet("or drag and drop").size(14))
    ]
    .spacing(5)
    .align_y(Alignment::Center);
    let content = stack![
        container(Space::new()).height(88).width(Fill),
        interaction::upload(app.motion_enabled(), hovering, pick.is_some()),
        container(
            column![
                caption,
                quiet("PNG, JPG, GIF, WebP · 8 MB").size(12),
                quiet("MP4, MOV, WebM · 32 MB · 3s loops").size(12)
            ]
            .spacing(5)
        )
        .padding(iced::Padding::default().left(74.))
        .center_y(Fill)
    ];
    let area = button(content)
        .padding(0)
        .width(Fill)
        .on_press_maybe(pick)
        .style(button::text);
    column![title, area].spacing(7).into()
}

fn footer(
    app: &App,
    target: Target,
    draft: &Editor,
    enabled: bool,
    save: Option<Message>,
    setup: bool,
) -> View<'static> {
    let event = move |action| Message::Identity(target, action);
    let mut footer = row![].spacing(10).align_y(Alignment::Center);
    if draft.saved {
        let success = row![
            art::saved(app.motion_enabled()),
            text("Changes saved").size(14).style(text::success)
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        footer = footer.push(success);
    } else if draft.dirty() && !draft.saving {
        footer = footer.push(
            row![
                container(Space::new())
                    .width(7)
                    .height(7)
                    .style(|theme| surface(colors(theme).accent, 4.)),
                quiet("Unsaved changes")
            ]
            .align_y(Alignment::Center)
            .spacing(8),
        );
    }
    footer = footer.push(Space::new().width(Fill));
    if draft.dirty() || draft.error.is_some() {
        footer = footer.push(control(
            app,
            button(text("Reset").font(MEDIUM).size(14))
                .padding([10, 14])
                .on_press_maybe(enabled.then(|| event(Event::Reset))),
            Tone::Quiet,
            Effect::Control,
        ));
    }
    footer
        .push(control(
            app,
            primary(
                if draft.processing() {
                    "Preparing loop…"
                } else if draft.saving {
                    "Saving…"
                } else if setup && draft.dirty() {
                    "Save and continue"
                } else if setup {
                    "Continue"
                } else {
                    "Save changes"
                },
                save,
            ),
            Tone::Primary,
            Effect::Control,
        ))
        .into()
}

fn arrival(app: &App, draft: &Editor, content: View<'static>) -> View<'static> {
    if let Some(start) = draft
        .portrait
        .arrival
        .filter(|start| start.elapsed().as_millis() < 200 && app.motion_enabled())
    {
        feedback::highlight(content, true, Effect::Arrival { start, own: false })
    } else {
        content
    }
}

fn portrait_control(
    app: &App,
    draft: &Editor,
    target: Target,
    face: View<'static>,
    size: f32,
    pick: Option<Message>,
) -> View<'static> {
    let personal = target == Target::Profile;
    let frame = |content: View<'static>| {
        container(content).padding(5).style(move |theme| {
            surface(
                colors(theme).raised,
                if personal { 80. } else { size * 0.23 + 5. },
            )
        })
    };
    let face = if draft.saved {
        face
    } else {
        arrival(app, draft, face)
    };
    if !draft.wide
        && draft.portrait.image.is_some()
        && let Some(dims) = draft.crop_dimensions()
    {
        let can_pan = draft.pan_axes() != (false, false);
        if can_pan && !draft.saving && !draft.loading {
            return frame(
                stack![face, interaction::handle(target, draft.active().crop, dims)].into(),
            )
            .into();
        }
        return frame(face).into();
    }
    let badge = container(icon(PENCIL).size(14)).center(30).style(|theme| {
        let c = colors(theme);
        container::Style {
            text_color: Some(c.accent),
            border: Border::default().rounded(16).width(2).color(c.raised),
            background: Some(c.selected.into()),
            ..Default::default()
        }
    });
    button(stack![
        frame(face),
        container(badge).align_right(Fill).align_bottom(Fill)
    ])
    .padding(0)
    .style(button::text)
    .on_press_maybe(pick)
    .into()
}

fn preview_card(
    app: &App,
    target: Target,
    (name, detail): (&str, &str),
    (face, mini, art): (View<'static>, View<'static>, View<'static>),
    wide: bool,
) -> View<'static> {
    let personal = target == Target::Profile;
    let title = if personal && !detail.trim().is_empty() {
        detail.trim()
    } else {
        name.trim()
    };
    let title = if title.is_empty() { "Preview" } else { title };
    let public = app.selected_community().is_some_and(|c| c.is_public);
    let subtitle = if personal && name.trim().is_empty() {
        "".to_owned()
    } else if personal {
        format!("@{}", name.trim().to_ascii_lowercase())
    } else if !detail.trim().is_empty() {
        detail.trim().to_owned()
    } else if public {
        "Public community".to_owned()
    } else {
        "Private community".to_owned()
    };
    let cover = if wide { 100. } else { 85. };
    let artwork = stack![
        container(art).width(Fill).height(cover),
        container(
            container(
                row![
                    icon(EYE).size(14),
                    text("Live preview").font(MEDIUM).size(12)
                ]
                .spacing(6)
                .align_y(Alignment::Center)
            )
            .padding([5, 9])
            .style(|_| container::Style {
                text_color: Some(NIGHT.title),
                ..surface(NIGHT.sidebar.scale_alpha(0.72), 16.)
            })
        )
        .padding(12)
        .align_x(if wide {
            Alignment::Start
        } else {
            Alignment::End
        })
        .width(Fill)
    ];
    let header = stack![
        column![artwork, Space::new().height(if wide { 59. } else { 47. })],
        container(face)
            .align_x(if wide {
                Alignment::Center
            } else {
                Alignment::Start
            })
            .width(Fill)
            .padding(if wide {
                iced::Padding::default().top(41.)
            } else {
                iced::Padding::default().top(38.).left(16.)
            })
    ];
    let title_text = heading(title, 20)
        .font(BOLD)
        .wrapping(text::Wrapping::Glyph);
    let card = if wide {
        let context = if personal {
            "In chat"
        } else {
            "In the sidebar"
        };
        let small: View = if personal && let Some(account) = &app.account {
            chat::preview(app, &account.profile.user.id.to_string(), title, mini)
        } else {
            row![
                mini,
                container(heading(title, 16).wrapping(text::Wrapping::None))
                    .width(Fill)
                    .clip(true),
                art::disclosure(false, false)
            ]
            .align_y(Alignment::Center)
            .spacing(7)
            .into()
        };
        column![
            header,
            container(
                column![
                    title_text.width(Fill).center(),
                    quiet(subtitle)
                        .width(Fill)
                        .center()
                        .wrapping(text::Wrapping::Glyph)
                ]
                .spacing(4)
            )
            .padding([14, 18])
            .width(Fill),
            container(column![divider(), quiet(context).font(MEDIUM).size(13), small].spacing(12))
                .padding(iced::Padding::new(20.).top(6.))
        ]
    } else {
        let summary = container(
            column![
                title_text.wrapping(text::Wrapping::None),
                quiet(subtitle).wrapping(text::Wrapping::None)
            ]
            .spacing(3),
        )
        .padding(iced::Padding::default().left(124.).top(95.).right(16.))
        .width(Fill)
        .clip(true);
        column![stack![column![header, Space::new().height(24)], summary]]
    };
    container(card.width(Fill)).style(plate).into()
}

fn crop_controls(target: Target, draft: &Editor, enabled: bool) -> View<'static> {
    let crop = draft.active().crop;
    let adjust = move |next| Message::Identity(target, Event::Adjust(next));
    let can_pan = draft.pan_axes() != (false, false);
    let action = if can_pan {
        if draft.wide {
            "Drag the strip to reposition"
        } else {
            "Drag the preview to reposition"
        }
    } else {
        "Zoom in to reposition"
    };
    let zoom: View = if enabled {
        slider(100..=300, crop.zoom, move |zoom| {
            adjust(Crop { zoom, ..crop })
        })
        .into()
    } else {
        Space::new().width(Fill).into()
    };
    column![
        row![
            heading("Zoom", 14),
            zoom,
            quiet(format!("{}%", crop.zoom))
                .width(42)
                .align_x(iced::alignment::Horizontal::Right)
        ]
        .spacing(12)
        .align_y(Alignment::Center),
        row![
            quiet(action).size(12).width(Fill),
            button(text("Recenter").size(13).font(MEDIUM))
                .padding([4, 6])
                .style(paint(Tone::Link))
                .on_press_maybe((enabled && (crop.x != 50 || crop.y != 50)).then(|| adjust(
                    Crop {
                        banner: crop.banner,
                        zoom: crop.zoom,
                        ..Crop::default()
                    }
                )))
        ]
        .align_y(Alignment::Center)
    ]
    .spacing(4)
    .into()
}

fn fields(
    target: Target,
    name: &str,
    detail: &str,
    enabled: bool,
    save: Option<Message>,
    changed: bool,
    setup: bool,
) -> View<'static> {
    let personal = target == Target::Profile;
    let event = move |action| Message::Identity(target, action);
    let limit = if personal { 100 } else { 160 };
    let name_field = column![
        heading(
            if personal {
                "Username"
            } else {
                "Community name"
            },
            14
        ),
        field(
            if personal {
                "username"
            } else {
                "Community name"
            },
            name
        )
        .on_input_maybe(enabled.then_some(move |v| event(Event::Name(v))))
        .on_submit_maybe(save.clone())
        .padding(12),
        quiet(if personal && changed {
            "Saving releases your previous username for others to use."
        } else if personal {
            "Used to sign in and find you in friend search."
        } else {
            "Shown to members and in public search if listed."
        })
        .size(12)
    ]
    .spacing(6);
    let detail_field = column![
        row![
            heading(
                if personal {
                    "Display name"
                } else {
                    "Description"
                },
                14
            )
            .width(Fill),
            quiet(format!("{} / {limit}", detail.chars().count())).size(12)
        ],
        field(
            if personal {
                "Use my username"
            } else {
                "What brings everyone together?"
            },
            detail
        )
        .on_input_maybe(enabled.then_some(move |v| event(Event::Detail(v))))
        .on_submit_maybe(save.clone())
        .padding(12)
    ]
    .spacing(6);
    if personal && !setup {
        column![detail_field, name_field]
    } else {
        column![name_field, detail_field]
    }
    .spacing(18)
    .into()
}
