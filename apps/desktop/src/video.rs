use std::collections::{HashMap, HashSet};

use iced::widget::image::Handle;
use relay_media_server::video::{MAX_VIDEO_SUBSCRIPTIONS, SourceKind, codec::ProfilePreset};
use relay_protocol::v1::VideoCatalog;

mod platform;
mod runtime;

pub use platform::{AudioMode, Source, sources};
pub use runtime::run;

#[derive(Clone)]
pub struct Selection {
    pub revision: u64,
    pub source: Source,
    pub live: bool,
    pub audio: AudioMode,
}

#[derive(Clone, Default)]
pub struct Request {
    pub capture: [Option<Selection>; 2],
    pub watching: Vec<u64>,
    pub preset: ProfilePreset,
    pub visible: bool,
}

#[derive(Clone, Debug)]
pub enum Action {
    FindSources,
    Sources(Result<Vec<Source>, String>),
    Pick(Source),
    Confirm(SourceKind),
    Stop(SourceKind),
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
    pub available: bool,
    pub sources: Vec<Source>,
    pub finding: bool,
    pub request: Request,
    pub catalog: VideoCatalog,
    pub previews: [Option<Handle>; 2],
    pub frames: HashMap<u64, Handle>,
    pub decoders: HashMap<u64, &'static str>,
    pub status: [String; 2],
    pub metrics: [String; 2],
    pub error: Option<String>,
    pub muted_audio: HashSet<u64>,
    revision: u64,
}

impl ViewState {
    pub fn act(&mut self, action: Action) {
        match action {
            Action::FindSources => self.finding = true,
            Action::Sources(result) => {
                self.finding = false;
                match result {
                    Ok(sources) => self.sources = sources,
                    Err(error) => self.error = Some(error),
                }
            }
            Action::Pick(source) if self.available && self.request.visible => {
                let index = source.kind().index();
                self.revision += 1;
                self.previews[index] = None;
                self.status[index] = "Opening preview…".into();
                self.error = None;
                self.request.capture[index] = Some(Selection {
                    revision: self.revision,
                    source,
                    live: false,
                    audio: AudioMode::Off,
                });
            }
            Action::Confirm(kind) => {
                if self.previews[kind.index()].is_some()
                    && self.request.visible
                    && let Some(selection) = &mut self.request.capture[kind.index()]
                {
                    selection.live = true;
                    self.previews[kind.index()] = None;
                    self.status[kind.index()] = "Starting…".into();
                }
            }
            Action::Stop(kind) => self.clear(kind),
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
                    self.frames.remove(&id);
                } else if self.request.watching.len() < MAX_VIDEO_SUBSCRIPTIONS
                    && self
                        .catalog
                        .publications
                        .iter()
                        .any(|p| p.id == id && !p.local)
                {
                    self.request.watching.push(id);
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
                    for kind in SourceKind::ALL {
                        self.clear(kind);
                    }
                    self.request.watching.clear();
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
                self.frames
                    .retain(|id, _| self.request.watching.contains(id));
                self.decoders
                    .retain(|id, _| self.request.watching.contains(id));
                self.muted_audio
                    .retain(|id| catalog.publications.iter().any(|p| p.id == *id));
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
                if self.request.visible && self.request.watching.contains(&id) =>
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

    fn clear(&mut self, kind: SourceKind) {
        self.request.capture[kind.index()] = None;
        self.previews[kind.index()] = None;
        self.status[kind.index()].clear();
        self.metrics[kind.index()].clear();
    }
}
