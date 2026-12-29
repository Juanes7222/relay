use super::*;
use relay_protocol::v1::VideoPublication;

fn publication(id: u64, kind: VideoSourceKind, local: bool) -> VideoPublication {
    VideoPublication {
        id,
        kind: kind as i32,
        local,
        ..Default::default()
    }
}

#[test]
fn a_background_overlay_receives_cameras_and_releases_them_when_turned_off() {
    let mut video = ViewState::default();
    video.event(Event::Catalog(VideoCatalog {
        publications: vec![
            publication(1, VideoSourceKind::Screen, false),
            publication(2, VideoSourceKind::Camera, true),
            publication(3, VideoSourceKind::Camera, false),
        ],
    }));
    video.act(Action::Watch(1));
    video.present(false, true, false);
    assert_eq!(video.request.subscriptions().collect::<Vec<_>>(), [3]);

    let frame = Handle::from_rgba(1, 1, vec![0, 0, 0, 255]);
    video.event(Event::Frame(3, frame.clone(), "test"));
    assert!(video.frames.contains_key(&3));

    video.present(false, false, false);
    video.event(Event::Frame(3, frame, "test"));
    assert!(video.frames.is_empty());
    assert!(video.request.subscriptions().next().is_none());
    assert_eq!(video.request.watching, [1]);
}

#[test]
fn overlay_reuses_room_cameras_without_evicting_manually_watched_video() {
    let mut video = ViewState::default();
    video.event(Event::Catalog(VideoCatalog {
        publications: vec![
            publication(1, VideoSourceKind::Screen, false),
            publication(2, VideoSourceKind::Screen, false),
            publication(3, VideoSourceKind::Screen, false),
            publication(4, VideoSourceKind::Camera, false),
            publication(5, VideoSourceKind::Camera, false),
        ],
    }));
    for id in [1, 2, 3, 5] {
        video.act(Action::Watch(id));
    }
    video.present(true, true, false);
    assert_eq!(video.request.overlay_cameras, [5]);
    assert_eq!(
        video.request.subscriptions().collect::<Vec<_>>(),
        [1, 2, 3, 5]
    );
}

#[test]
fn a_floating_camera_and_the_overlay_share_a_subscription() {
    let mut video = ViewState::default();
    video.event(Event::Catalog(VideoCatalog {
        publications: vec![
            publication(1, VideoSourceKind::Screen, false),
            publication(2, VideoSourceKind::Camera, false),
            publication(3, VideoSourceKind::Camera, false),
        ],
    }));
    video.act(Action::Watch(1));
    video.act(Action::Watch(2));
    video.present(false, true, true);
    assert_eq!(video.request.overlay_cameras, [2, 3]);
    assert_eq!(video.request.subscriptions().collect::<Vec<_>>(), [2, 3]);
    video.next_floating();
    video.present(false, true, true);
    assert_eq!(video.request.subscriptions().collect::<Vec<_>>(), [1, 2, 3]);
    video.present(false, false, true);
    assert_eq!(video.request.subscriptions().collect::<Vec<_>>(), [1]);
}
