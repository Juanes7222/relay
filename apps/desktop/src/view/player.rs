use super::*;
use crate::model::player::Action;
use iced::{
    mouse::Interaction,
    widget::{column, mouse_area, stack},
    window::{Direction, Id},
};

fn edge(id: Id, direction: Direction) -> View<'static> {
    use Direction::*;
    let (width, height, cursor) = match direction {
        North | South => (Fill, 5.into(), Interaction::ResizingVertically),
        East | West => (5.into(), Fill, Interaction::ResizingHorizontally),
        NorthWest | SouthEast => (18.into(), 5.into(), Interaction::ResizingDiagonallyDown),
        NorthEast | SouthWest => (18.into(), 5.into(), Interaction::ResizingDiagonallyUp),
    };
    mouse_area(Space::new().width(width).height(height))
        .interaction(cursor)
        .on_press(Message::Player(id, Action::Resize(direction)))
        .into()
}

pub(super) fn floating(app: &App, id: Id) -> View<'_> {
    use Direction::*;
    let Some(video) = app.call.as_ref().map(|call| &call.video) else {
        return Space::new().into();
    };
    let Some(stream) = video.request.floating else {
        return Space::new().into();
    };
    let Some(source) = video
        .catalog
        .publications
        .iter()
        .find(|p| p.id == stream && !p.local)
    else {
        return Space::new().into();
    };

    let drag = Message::Player(id, Action::Drag);
    let identity = row![
        avatar(app, &source.user_id, 30.),
        column![
            heading(app.participant_name(&source.user_id), 14)
                .width(Fill)
                .wrapping(text::Wrapping::None),
            row![presence(), quiet(sharing::stream_type(source)).size(11)]
                .align_y(Alignment::Center)
                .spacing(5),
        ]
        .width(Fill)
    ]
    .align_y(Alignment::Center)
    .spacing(8);
    let mut bar = row![
        mouse_area(container(identity).padding([0, 8]).center_y(40).width(Fill))
            .interaction(Interaction::Grab)
            .on_press(drag.clone())
    ]
    .align_y(Alignment::Center)
    .spacing(4);
    if video.request.watching.len() > 1 {
        bar = bar.push(tool(
            app,
            CHEVRON_RIGHT,
            "Next stream",
            Message::Player(id, Action::Next),
            Tone::Quiet,
        ));
    }
    if source.has_audio {
        let muted = video.muted_audio.contains(&stream);
        bar = bar.push(tool(
            app,
            if muted { VOLUME_X } else { VOLUME_2 },
            if muted {
                "Unmute shared audio"
            } else {
                "Mute shared audio"
            },
            Message::Video(crate::video::Action::MuteShared(stream)),
            if muted { Tone::Danger } else { Tone::Quiet },
        ));
    }
    bar = bar
        .push(tool(
            app,
            MAXIMIZE,
            "Back to voice room",
            Message::Player(id, Action::Return),
            Tone::Selected,
        ))
        .push(tool(
            app,
            X,
            "Stop watching",
            Message::Player(id, Action::Close),
            Tone::Quiet,
        ));
    let picture = sharing::stage(video.frames.get(&stream), Fill, "Waiting for video…");
    let controls = container(bar)
        .width(Fill)
        .padding([3, 4])
        .style(|theme| surface(colors(theme).raised.scale_alpha(0.96), 12.));
    let body = stack![
        mouse_area(picture)
            .interaction(Interaction::Grab)
            .on_press(drag),
        feedback::highlight(
            controls.into(),
            !app.prefs.reduce_motion,
            Effect::PlayerControls
        )
    ]
    .width(Fill)
    .height(Fill);
    container(column![
        row![edge(id, NorthWest), edge(id, North), edge(id, NorthEast)],
        row![edge(id, West), body, edge(id, East)].height(Fill),
        row![edge(id, SouthWest), edge(id, South), edge(id, SouthEast)]
    ])
    .style(|theme| surface(colors(theme).sidebar, 0.))
    .into()
}
