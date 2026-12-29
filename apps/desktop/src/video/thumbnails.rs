use futures_util::{StreamExt, stream};
use iced::{Task, task, widget::image::Handle};
use std::time::Duration;

use super::{Panel, Source, SourceGroup, ViewState, platform};

pub const PAGE_SIZE: usize = 6;

#[derive(Clone)]
pub struct Thumbnail {
    generation: u64,
    image: Option<Handle>,
}

#[derive(Default)]
pub struct Tiles {
    pub page: usize,
    pub hidden: bool,
    pub images: Vec<Option<Handle>>,
    generation: u64,
    loading: Option<task::Handle>,
}

impl Tiles {
    pub(super) fn open(&mut self, group: SourceGroup) {
        self.hidden = group == SourceGroup::Camera;
        self.reset(0);
    }

    pub(super) fn reset(&mut self, page: usize) {
        self.loading = None;
        self.images.clear();
        self.generation = self.generation.wrapping_add(1);
        self.page = page;
    }

    pub fn accept(&mut self, result: Thumbnail) {
        if self.generation == result.generation && self.images.len() < PAGE_SIZE {
            self.images.push(result.image);
        }
    }
}

impl ViewState {
    pub fn matching_sources(&self) -> impl Iterator<Item = &Source> {
        let query = self.filter.trim().to_lowercase();
        self.sources.iter().filter(move |s| {
            self.panel == Panel::Sources(s.group())
                && (query.is_empty() || s.name.to_lowercase().contains(&query))
        })
    }

    pub fn thumbnails(&mut self) -> Task<Thumbnail> {
        if !matches!(self.panel, Panel::Sources(_))
            || !self.request.visible
            || !self.available
            || self.finding
            || self.error.is_some()
            || self.tiles.hidden
            || self.tiles.loading.is_some()
        {
            return Task::none();
        }
        let sources: Vec<_> = self
            .matching_sources()
            .skip(self.tiles.page * PAGE_SIZE)
            .take(PAGE_SIZE)
            .cloned()
            .collect();
        if sources.is_empty() {
            return Task::none();
        }
        let generation = self.tiles.generation;
        // Debounce typing and tab changes before opening any native device.
        let snapshots = stream::once(async move {
            tokio::time::sleep(Duration::from_millis(170)).await;
            stream::iter(sources)
        })
        .flatten()
        .then(platform::thumbnail);
        let (task, cancel) =
            Task::run(snapshots, move |image| Thumbnail { generation, image }).abortable();
        self.tiles.loading = Some(cancel.abort_on_drop());
        task
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::Action;

    #[test]
    fn page_changes_discard_late_images_and_camera_previews_require_opt_in() {
        let mut tiles = Tiles::default();
        tiles.open(SourceGroup::Window);
        let old = Thumbnail {
            generation: tiles.generation,
            image: None,
        };
        tiles.accept(old.clone());
        assert_eq!(tiles.images.len(), 1);
        tiles.reset(1);
        tiles.accept(old.clone());
        assert!(tiles.images.is_empty());
        tiles.open(SourceGroup::Camera);
        assert!(tiles.hidden);
        let mut state = ViewState {
            panel: Panel::Sources(SourceGroup::Camera),
            tiles,
            ..ViewState::default()
        };
        state.act(Action::ToggleThumbnails);
        assert!(!state.tiles.hidden);
        state.act(Action::Browse(SourceGroup::Display));
        state.act(Action::Browse(SourceGroup::Camera));
        assert!(state.tiles.hidden);
        state.act(Action::Close);
        state.tiles.accept(old);
        assert!(state.tiles.images.is_empty());
    }
}
