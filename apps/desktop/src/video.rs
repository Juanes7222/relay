use std::collections::{HashMap, HashSet};

use iced::widget::image::Handle;
use relay_media_server::video::{MAX_VIDEO_SUBSCRIPTIONS, SourceKind, codec::ProfilePreset};
use relay_protocol::v1::{VideoCatalog, VideoSourceKind};

mod cadence;
mod platform;
mod runtime;
mod thumbnails;
pub use thumbnails::{PAGE_SIZE, Thumbnail};
#[cfg(test)]
pub(crate) mod sharing_tests;

pub use platform::{AudioMode, Source, SourceGroup, sources};
pub use runtime::run;

#[derive(Clone, PartialEq, Eq)]
pub struct Selection {
    pub revision: u64,
    pub source: Source,
    pub live: bool,
    pub audio: AudioMode,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Request {
    pub capture: [Option<Selection>; 2],
    pub watching: Vec<u64>,
    pub preset: ProfilePreset,
    pub visible: bool,
    pub floating: Option<u64>,
    pub overlay_cameras: Vec<u64>,
}

impl Request {
    fn displayed(&self) -> &[u64] {
        if self.visible {
            &self.watching
        } else {
            self.floating.as_slice()
        }
    }

    pub fn subscriptions(&self) -> impl Iterator<Item = u64> + '_ {
        let watching = self.displayed();
        watching
            .iter()
            .copied()
            .chain(
                self.overlay_cameras
                    .iter()
                    .copied()
                    .filter(|id| !watching.contains(id)),
            )
            .take(MAX_VIDEO_SUBSCRIPTIONS)
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    #[default]
    Room,
    Sources(SourceGroup),
    Preview(SourceKind),
    Theater(u64),
}

#[derive(Clone, Debug)]
pub enum Action {
    Browse(SourceGroup),
    Filter(String),
    Page(usize),
    ToggleThumbnails,
    Close,
    Expand(u64),
    FindSources,
    FindCameras,
    Sources(Result<Vec<Source>, String>),
    Pick(Source),
    Confirm(SourceKind),
    Stop(SourceKind),
    ResumeCamera,
    Quality(ProfilePreset),
    Watch(u64),
    Audio(AudioMode),
    MuteShared(u64),
}

#[derive(Clone)]
pub enum Event {
    Available(bool),
    Catalog(VideoCatalog),
    Preview(SourceKind, u64, Handle),
    Frame(u64, Handle, &'static str),
    Status(SourceKind, u64, String),
    Metrics(SourceKind, u64, String),
    Failed(SourceKind, u64, String),
    AudioFailed(u64, String),
}

#[derive(Default)]
pub struct ViewState {
    pub panel: Panel,
    pub available: bool,
    pub sources: Vec<Source>,
    pub finding: bool,
    pub filter: String,
    pub tiles: thumbnails::Tiles,
    pub request: Request,
    pub catalog: VideoCatalog,
    pub previews: [Option<Handle>; 2],
    pub frames: HashMap<u64, Handle>,
    pub decoders: HashMap<u64, &'static str>,
    pub status: [String; 2],
    pub metrics: [String; 2],
    pub error: Option<String>,
    pub muted_audio: HashSet<u64>,
    confirmed_camera: Option<Source>,
    revision: u64,
    focused: Option<u64>,
}

impl ViewState {
    pub fn can_resume_camera(&self) -> bool {
        self.confirmed_camera.is_some()
    }

    pub fn next_floating(&mut self) {
        let watching = &self.request.watching;
        if let Some(index) = watching
            .iter()
            .position(|id| Some(*id) == self.request.floating)
        {
            self.focused = Some(watching[(index + 1) % watching.len()]);
        }
    }

    pub fn present(&mut self, room_visible: bool, overlay_cameras: bool, float: bool) {
        if self.request.visible && !room_visible {
            self.act(Action::Close);
        }
        self.request.visible = room_visible;
        if room_visible && self.focused.is_none() {
            self.focused = self.request.watching.last().copied();
        }
        self.request.floating = self.focused.filter(|_| float && !room_visible);
        self.request.overlay_cameras.clear();
        if overlay_cameras {
            let watching = if room_visible {
                &self.request.watching[..]
            } else {
                self.request.floating.as_slice()
            };
            let cameras = self
                .catalog
                .publications
                .iter()
                .filter(|item| !item.local && item.kind == VideoSourceKind::Camera as i32)
                .map(|item| item.id);
            self.request.overlay_cameras.extend(
                cameras
                    .clone()
                    .filter(|id| watching.contains(id))
                    .chain(
                        cameras
                            .filter(|id| !watching.contains(id))
                            .take(MAX_VIDEO_SUBSCRIPTIONS.saturating_sub(watching.len())),
                    )
                    .take(2),
            );
        }
        self.frames
            .retain(|id, _| self.request.subscriptions().any(|selected| selected == *id));
        self.decoders.retain(|id, _| self.frames.contains_key(id));
    }

    pub fn act(&mut self, action: Action) {
        match action {
            Action::FindSources | Action::FindCameras if self.available && self.request.visible => {
                if matches!(action, Action::FindCameras) {
                    self.cancel_preview();
                    self.filter.clear();
                    self.tiles.open(SourceGroup::Camera);
                    self.panel = Panel::Sources(SourceGroup::Camera);
                } else if self.panel == Panel::Room {
                    self.panel = Panel::Sources(SourceGroup::Window);
                }
                self.tiles.reset(0);
                self.finding = true;
                self.error = None;
            }
            Action::Browse(group)
                if matches!(self.panel, Panel::Sources(_) | Panel::Preview(_)) =>
            {
                self.cancel_preview();
                self.filter.clear();
                self.tiles.open(group);
                self.panel = Panel::Sources(group);
            }
            Action::Filter(query) if matches!(self.panel, Panel::Sources(_)) => {
                self.filter = query;
                self.tiles.reset(0);
            }
            Action::Page(page) if matches!(self.panel, Panel::Sources(_)) => {
                if page < self.matching_sources().count().div_ceil(PAGE_SIZE) {
                    self.tiles.reset(page);
                }
            }
            Action::ToggleThumbnails if matches!(self.panel, Panel::Sources(_)) => {
                self.tiles.hidden = !self.tiles.hidden;
                self.tiles.reset(self.tiles.page);
            }
            Action::Close => {
                self.cancel_preview();
                self.filter.clear();
                self.panel = Panel::Room;
                self.tiles.open(SourceGroup::Window);
                self.sources.clear();
            }
            Action::Expand(id)
                if self.panel == Panel::Room && self.request.watching.contains(&id) =>
            {
                self.focused = Some(id);
                self.panel = Panel::Theater(id);
            }
            Action::Sources(result) => {
                self.finding = false;
                let Panel::Sources(group) = self.panel else {
                    return;
                };
                match result {
                    Ok(sources) => {
                        if group != SourceGroup::Camera
                            && !sources.iter().any(|s| s.group() == group)
                            && let Some(first) = sources
                                .iter()
                                .find(|source| source.kind() == SourceKind::Screen)
                        {
                            self.tiles.open(first.group());
                            self.panel = Panel::Sources(first.group());
                        }
                        self.sources = sources;
                    }
                    Err(error) => self.error = Some(error),
                }
            }
            Action::Pick(source)
                if self.available
                    && self.request.visible
                    && !self.finding
                    && self.panel == Panel::Sources(source.group())
                    && self.sources.contains(&source) =>
            {
                self.filter.clear();
                self.tiles.reset(0);
                self.panel = Panel::Preview(source.kind());
                self.select_source(source, false);
            }
            Action::Confirm(kind) => {
                if self.panel == Panel::Preview(kind)
                    && self.previews[kind.index()].is_some()
                    && self.request.visible
                    && let Some(selection) = &mut self.request.capture[kind.index()]
                {
                    selection.live = true;
                    if kind == SourceKind::Camera {
                        self.confirmed_camera = Some(selection.source.clone());
                    }
                    self.panel = Panel::Room;
                    self.sources.clear();
                    self.tiles.open(SourceGroup::Window);
                    self.previews[kind.index()] = None;
                    self.status[kind.index()] = "Starting…".into();
                }
            }
            Action::Stop(kind) => self.clear(kind),
            Action::ResumeCamera
                if self.available && self.request.capture[SourceKind::Camera.index()].is_none() =>
            {
                if let Some(source) = self.confirmed_camera.clone() {
                    self.select_source(source, true);
                }
            }
            Action::Quality(preset) => self.request.preset = preset,
            Action::Audio(mode) => {
                if let Some(selection) = &mut self.request.capture[SourceKind::Screen.index()]
                    && !selection.live
                    && (mode != AudioMode::Application
                        || selection.source.supports_application_audio())
                {
                    selection.audio = mode;
                }
            }
            Action::MuteShared(id) => {
                if !self.muted_audio.remove(&id) {
                    self.muted_audio.insert(id);
                }
            }
            Action::Watch(id) => {
                if self.request.watching.contains(&id) {
                    self.request.watching.retain(|watching| *watching != id);
                    if self.focused == Some(id) {
                        self.focused = None;
                    }
                    if self.panel == Panel::Theater(id) {
                        self.panel = Panel::Room;
                    }
                } else if self.request.watching.len() < MAX_VIDEO_SUBSCRIPTIONS
                    && self
                        .catalog
                        .publications
                        .iter()
                        .any(|p| p.id == id && !p.local)
                {
                    self.request.watching.push(id);
                    self.focused = Some(id);
                }
            }
            _ => {}
        }
    }

    pub fn event(&mut self, event: Event) {
        match event {
            Event::Available(available) => {
                self.available = available;
                if !available {
                    self.act(Action::Close);
                    self.confirmed_camera = None;
                    self.error = None;
                    self.filter.clear();
                    for kind in SourceKind::ALL {
                        self.clear(kind);
                    }
                    self.request.watching.clear();
                    self.focused = None;
                    self.request.floating = None;
                    self.request.overlay_cameras.clear();
                    self.catalog = VideoCatalog::default();
                    self.frames.clear();
                    self.decoders.clear();
                    self.muted_audio.clear();
                }
            }
            Event::Catalog(catalog) => {
                self.request
                    .watching
                    .retain(|id| catalog.publications.iter().any(|p| p.id == *id && !p.local));
                self.focused = self.focused.filter(|id| self.request.watching.contains(id));
                self.muted_audio
                    .retain(|id| catalog.publications.iter().any(|p| p.id == *id));
                if let Panel::Theater(id) = self.panel
                    && !self.request.watching.contains(&id)
                {
                    self.panel = Panel::Room;
                }
                self.catalog = catalog;
            }
            Event::Preview(kind, revision, frame)
                if self.matches(kind, revision) && self.request.visible =>
            {
                if self.request.capture[kind.index()]
                    .as_ref()
                    .is_some_and(|s| !s.live)
                {
                    self.previews[kind.index()] = Some(frame);
                    self.status[kind.index()] = "Local preview".into();
                }
            }
            Event::Frame(id, frame, decoder)
                if self.request.subscriptions().any(|selected| selected == id) =>
            {
                self.frames.insert(id, frame);
                self.decoders.insert(id, decoder);
            }
            Event::Status(kind, revision, status) if self.matches(kind, revision) => {
                self.status[kind.index()] = status;
            }
            Event::Metrics(kind, revision, metrics) if self.matches(kind, revision) => {
                self.metrics[kind.index()] = metrics;
            }
            Event::Failed(kind, revision, error) if self.matches(kind, revision) => {
                if kind == SourceKind::Camera
                    && self.request.capture[kind.index()]
                        .as_ref()
                        .map(|selection| &selection.source)
                        == self.confirmed_camera.as_ref()
                {
                    self.confirmed_camera = None;
                }
                self.clear(kind);
                self.error = Some(error);
            }
            Event::AudioFailed(revision, error) if self.matches(SourceKind::Screen, revision) => {
                if let Some(selection) = &mut self.request.capture[SourceKind::Screen.index()] {
                    selection.audio = AudioMode::Off;
                }
                self.error = Some(error);
            }
            _ => {}
        }
    }

    fn matches(&self, kind: SourceKind, revision: u64) -> bool {
        self.request.capture[kind.index()]
            .as_ref()
            .is_some_and(|s| s.revision == revision)
    }

    fn select_source(&mut self, source: Source, live: bool) {
        let index = source.kind().index();
        self.revision += 1;
        self.request.capture[index] = Some(Selection {
            revision: self.revision,
            source,
            live,
            audio: AudioMode::Off,
        });
        self.metrics[index].clear();
        self.previews[index] = None;
        self.status[index] = if live {
            "Starting…"
        } else {
            "Opening preview…"
        }
        .into();
        self.error = None;
    }

    fn cancel_preview(&mut self) {
        if let Panel::Preview(kind) = self.panel {
            self.clear(kind);
        }
    }

    fn clear(&mut self, kind: SourceKind) {
        if self.panel == Panel::Preview(kind) {
            self.panel = Panel::Room;
        }
        self.request.capture[kind.index()] = None;
        self.previews[kind.index()] = None;
        self.status[kind.index()].clear();
        self.metrics[kind.index()].clear();
    }
}

#[cfg(test)]
mod overlay_tests;
