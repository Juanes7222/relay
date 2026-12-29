use std::fmt;

use serde::{Deserialize, Serialize};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::Overlay;
#[cfg(windows)]
pub(crate) use windows::snap::enable_player_snap;

#[cfg(windows)]
use crate::model::App;
#[cfg(windows)]
use iced::{Color, widget::image::Handle};

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct OverlayPreferences {
    pub enabled: bool,
    pub corner: Corner,
    pub cameras: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum Corner {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

#[cfg(windows)]
impl Corner {
    pub const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];
}

impl fmt::Display for Corner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TopLeft => "Top left",
            Self::TopRight => "Top right",
            Self::BottomLeft => "Bottom left",
            Self::BottomRight => "Bottom right",
        })
    }
}

#[cfg(windows)]
#[derive(PartialEq)]
pub(crate) struct Scene {
    corner: Corner,
    people: Vec<Person>,
    more: usize,
    cameras: Vec<Camera>,
}

#[cfg(windows)]
#[derive(PartialEq)]
struct Person {
    name: String,
    color: Color,
    speaking: bool,
    badges: [Option<char>; 2],
}

#[cfg(windows)]
#[derive(PartialEq)]
struct Camera {
    name: String,
    frame: Handle,
}

#[cfg(windows)]
impl Scene {
    pub(crate) fn for_app(app: &App) -> Option<Self> {
        const MAX_PEOPLE: usize = 8;

        let (call, account) = app.call.as_ref().zip(app.account.as_ref())?;
        if !app.prefs.overlay.enabled || call.status != "Connected" {
            return None;
        }
        let user = &account.profile.user;
        let own = user.id.to_string();
        let person = |id: &str, name, local| Person {
            name,
            color: crate::view::avatar_color(id),
            speaking: if local {
                call.local_speaking()
            } else {
                call.audible(id)
            },
            badges: crate::view::audio_badges(call, id, local),
        };
        let mut people = vec![person(&own, user.username.clone(), true)];
        people.extend(
            call.participants()
                .iter()
                .filter(|id| {
                    *id != &own && !id.starts_with(relay_media_server::video::SHARE_AUDIO_PREFIX)
                })
                .map(|id| person(id, app.participant_name(id), false)),
        );
        let more = people.len().saturating_sub(MAX_PEOPLE);
        if more > 0 {
            // Keep the local indicators visible even when eight others are speaking.
            let pinned = usize::from(call.muted || call.deafened);
            people[pinned..].sort_by_key(|person| !person.speaking);
            people.truncate(MAX_PEOPLE);
        }
        let cameras = call
            .video
            .request
            .overlay_cameras
            .iter()
            .filter_map(|id| {
                let frame = call.video.frames.get(id)?.clone();
                let publisher = call
                    .video
                    .catalog
                    .publications
                    .iter()
                    .find(|p| p.id == *id)?;
                Some(Camera {
                    name: app.participant_name(&publisher.user_id),
                    frame,
                })
            })
            .collect();
        Some(Self {
            corner: app.prefs.overlay.corner,
            people,
            more,
            cameras,
        })
    }
}
