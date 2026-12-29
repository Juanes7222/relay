use super::*;
use relay_protocol::v1::VideoPublication;

fn room() -> ViewState {
    let mut state = ViewState::default();
    state.event(Event::Available(true));
    state.request.visible = true;
    state
}

pub(crate) fn display() -> Source {
    Source {
        #[cfg(windows)]
        device: platform::Device::Monitor(1),
        #[cfg(not(windows))]
        device: platform::Device::Unsupported,
        name: "Display 1".into(),
    }
}

pub(crate) fn frame() -> Handle {
    Handle::from_rgba(1, 1, vec![0, 0, 0, 255])
}

#[cfg(windows)]
pub(crate) fn camera() -> Source {
    Source {
        device: platform::Device::Camera(
            nokhwa::utils::CameraIndex::Index(0),
            "test-camera".into(),
        ),
        name: "Camera · Test".into(),
    }
}

#[cfg(windows)]
#[test]
fn a_background_resume_requires_a_camera_confirmed_in_this_media_session() {
    let mut state = room();
    let kind = SourceKind::Camera;
    let index = kind.index();
    state.act(Action::FindCameras);
    state.act(Action::Sources(Ok(vec![display(), camera()])));
    assert_eq!(state.panel, Panel::Sources(SourceGroup::Camera));
    state.act(Action::Pick(camera()));
    let first = state.request.capture[index].as_ref().unwrap().revision;
    state.act(Action::Confirm(kind));
    state.present(false, false, false);
    state.act(Action::ResumeCamera);
    assert!(state.request.capture[index].is_none());

    state.present(true, false, false);
    state.act(Action::FindCameras);
    state.act(Action::Sources(Ok(vec![camera()])));
    state.act(Action::Pick(camera()));
    let confirmed = state.request.capture[index].as_ref().unwrap().revision;
    state.event(Event::Preview(kind, first, frame()));
    assert!(state.previews[index].is_none());
    state.event(Event::Preview(kind, confirmed, frame()));
    state.act(Action::Confirm(kind));
    state.act(Action::Stop(kind));
    state.present(false, false, false);
    state.act(Action::ResumeCamera);
    let resumed = state.request.capture[index].as_ref().unwrap();
    assert!(resumed.live);
    assert_eq!(resumed.source, camera());
    assert!(resumed.revision > confirmed);

    state.event(Event::Available(false));
    state.event(Event::Available(true));
    state.act(Action::ResumeCamera);
    assert!(state.request.capture[index].is_none());
}

#[test]
fn choosing_and_changing_a_source_never_starts_a_broadcast() {
    let mut state = room();
    state.act(Action::FindSources);
    state.act(Action::Sources(Ok(vec![display()])));
    assert_eq!(state.panel, Panel::Sources(SourceGroup::Display));
    assert!(state.request.capture.iter().all(Option::is_none));
    let screen = SourceKind::Screen;
    let i = screen.index();
    state.act(Action::Pick(display()));
    let first = state.request.capture[i].as_ref().unwrap().revision;
    state.act(Action::Confirm(screen));
    assert!(!state.request.capture[i].as_ref().unwrap().live);
    state.act(Action::Audio(AudioMode::System));
    state.act(Action::Browse(SourceGroup::Display));
    assert!(state.request.capture[i].is_none());
    state.act(Action::Pick(display()));
    state.event(Event::Preview(screen, first, frame()));
    assert!(state.previews[i].is_none());
    state.act(Action::Audio(AudioMode::Application));
    let selected = state.request.capture[i].as_ref().unwrap();
    assert_eq!(selected.audio, AudioMode::Off);
    state.event(Event::Preview(screen, selected.revision, frame()));
    state.act(Action::Confirm(screen));
    assert!(state.request.capture[i].as_ref().unwrap().live);
    assert!(state.previews[i].is_none());
    assert_eq!(state.panel, Panel::Room);
    state.act(Action::FindSources);
    state.act(Action::Close);
    assert!(state.request.capture[i].as_ref().unwrap().live);
}

#[test]
fn closing_before_enumeration_or_preview_finishes_discards_late_results() {
    let mut state = room();
    state.act(Action::FindSources);
    state.act(Action::Close);
    state.act(Action::Sources(Ok(vec![display()])));
    assert_eq!(state.panel, Panel::Room);
    assert!(state.sources.is_empty());
    state.act(Action::FindSources);
    state.act(Action::Sources(Ok(vec![display()])));
    state.act(Action::Pick(display()));
    state.act(Action::Close);
    state.event(Event::Preview(SourceKind::Screen, 1, frame()));
    assert!(state.previews.iter().all(Option::is_none));
    assert!(state.request.capture.iter().all(Option::is_none));
}

#[test]
fn theater_reuses_a_subscription_and_exits_when_the_stream_disappears() {
    let mut state = room();
    let publications = (1..=6)
        .map(|id| VideoPublication {
            id,
            kind: SourceKind::Screen.wire() as i32,
            local: id == 6,
            ..Default::default()
        })
        .collect();
    state.event(Event::Catalog(VideoCatalog { publications }));
    state.act(Action::Watch(6));
    state.act(Action::Expand(1));
    assert_eq!(state.panel, Panel::Room);
    assert!(state.request.watching.is_empty());
    for id in 1..=5 {
        state.act(Action::Watch(id));
    }
    assert_eq!(state.request.watching.len(), MAX_VIDEO_SUBSCRIPTIONS);
    let selected = state.request.watching.clone();
    state.event(Event::Frame(1, frame(), "test"));
    state.act(Action::Expand(1));
    assert_eq!(state.panel, Panel::Theater(1));
    assert_eq!(state.request.watching, selected);
    state.act(Action::Close);
    assert_eq!(state.request.watching, selected);
    state.act(Action::Expand(1));
    state.act(Action::Watch(1));
    assert_eq!(state.panel, Panel::Room);
    state.act(Action::Expand(2));
    state.event(Event::Catalog(VideoCatalog::default()));
    assert_eq!(state.panel, Panel::Room);
    assert!(state.request.watching.is_empty());
}

#[test]
fn paging_and_filtering_only_load_the_current_set_of_sources() {
    let mut state = room();
    state.act(Action::FindSources);
    let sources = (0..PAGE_SIZE + 1)
        .map(|index| Source {
            name: format!("Display {index}"),
            ..display()
        })
        .collect();
    state.act(Action::Sources(Ok(sources)));
    state.act(Action::Page(1));
    assert_eq!(state.tiles.page, 1);
    state.act(Action::Page(2));
    assert_eq!(state.tiles.page, 1);
    state.act(Action::Filter("DISPLAY 1".into()));
    assert_eq!(state.tiles.page, 0);
    assert_eq!(state.matching_sources().count(), 1);
    state.act(Action::ToggleThumbnails);
    assert!(state.tiles.hidden);
    assert!(state.request.capture.iter().all(Option::is_none));
}
