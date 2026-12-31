use super::*;
use login_tests::click_in_window;
use remote::ViewData;

fn owner() -> App {
    let mut app = tests::voice_room();
    app.initializing = false;
    app.call = None;
    app.pane = Pane::Channels;
    app.prefs.reduce_motion = true;
    app.prefs.scale = 100;
    app.width = 1156.;
    let account = app.account.as_mut().unwrap();
    account.catalog.communities[0].role = Role::Owner;
    app
}

#[test]
fn connection_panel_tracks_unique_samples_and_clears_on_recovery() {
    let mut app = tests::voice_room();
    app.initializing = false;
    app.width = 760.;
    app.prefs.scale = 100;
    app.prefs.reduce_motion = true;
    click_in_window(&mut app, "Connected", 540.);
    assert!(app.diagnostics);
    click_in_window(&mut app, "Technical details", 540.);
    let call = app.call.as_mut().unwrap();
    assert!(call.connection_details);
    let start = Instant::now();
    for i in 0..25 {
        let sample = Some((
            start + Duration::from_secs(i * 3),
            NetworkStats {
                ice_rtt_ms: Some(i as f64),
                ..Default::default()
            },
        ));
        call.update_network(sample);
        call.update_network(sample);
    }
    assert_eq!(call.latency.len(), 20);
    assert_eq!(call.latency[0].1, 5.);
    drop(app.update(Message::Call(app.call_id, call::Event::Recovering)));
    assert!(app.call.as_ref().unwrap().latency.is_empty());
    click_in_window(&mut app, "Reconnecting", 540.);
    assert!(!app.diagnostics);
    drop(app.update(Message::Pane(Pane::Preferences)));
    click_in_window(&mut app, "Back to room", 540.);
    assert!(app.pane == Pane::Voice);
}

#[test]
#[cfg(windows)]
fn camera_and_screen_buttons_open_private_pickers_and_stop_live_tracks() {
    use crate::video::{
        Action, Event, Panel, SourceGroup,
        sharing_tests::{camera, display, frame},
    };
    use relay_media_server::video::SourceKind;

    let mut app = tests::voice_room();
    app.initializing = false;
    app.width = 1156.;
    app.prefs.scale = 100;
    app.prefs.reduce_motion = true;
    let id = app.call_id;
    drop(app.update(Message::Call(
        id,
        call::Event::Video(Event::Available(true)),
    )));
    for (start, stop, group, kind, source) in [
        (
            "Camera",
            "Stop camera",
            SourceGroup::Camera,
            SourceKind::Camera,
            camera(),
        ),
        (
            "Share screen",
            "Stop sharing",
            SourceGroup::Window,
            SourceKind::Screen,
            display(),
        ),
    ] {
        click_in_window(&mut app, start, 776.);
        assert_eq!(
            app.call.as_ref().unwrap().video.panel,
            Panel::Sources(group)
        );
        drop(app.update(Message::VideoSources(id, Ok(vec![source.clone()]))));
        drop(app.update(Message::Video(Action::Pick(source))));
        let selection = app.call.as_ref().unwrap().video.request.capture[kind.index()]
            .as_ref()
            .unwrap();
        assert!(!selection.live);
        let revision = selection.revision;
        drop(app.update(Message::Call(
            id,
            call::Event::Video(Event::Preview(kind, revision, frame())),
        )));
        drop(app.update(Message::Video(Action::Confirm(kind))));
        assert!(
            app.call.as_ref().unwrap().video.request.capture[kind.index()]
                .as_ref()
                .unwrap()
                .live
        );
        click_in_window(&mut app, stop, 776.);
        assert!(app.call.as_ref().unwrap().video.request.capture[kind.index()].is_none());
    }
}

#[test]
fn first_channel_choices_and_sidebar_shortcuts_open_the_right_editor() {
    for width in [760., 1156.] {
        let mut app = owner();
        app.width = width;
        app.account.as_mut().unwrap().catalog.channels.clear();
        click_in_window(&mut app, "Voice room", 540.);
        assert!(app.draft.creating_channel);
        assert_eq!(app.draft.kind, Kind::Voice);
        drop(app.update(Message::Dismiss));
        assert!(!app.draft.creating_channel);
        click_in_window(&mut app, "Add text channel", 540.);
        assert_eq!(app.draft.kind, Kind::Text);
        drop(app.update(Message::AdminField(AdminField::Channel, "general".into())));
        click_in_window(&mut app, "Create channel", 780.);
        assert!(app.remote_busy);
        drop(app.update(Message::Changed(app.generation, Err(Error::Network))));
        assert_eq!(app.draft.channel, "general");
        assert!(app.draft.creating_channel);
        assert!(!app.remote_busy);
    }
}

#[test]
fn editing_keeps_channel_type_and_cancel_returns_to_directory() {
    let mut app = owner();
    click_in_window(&mut app, "Edit", 780.);
    assert!(app.draft.editing.is_some());
    drop(app.update(Message::ChannelKind(Kind::Text)));
    assert_eq!(app.draft.kind, Kind::Voice);
    click_in_window(&mut app, "Cancel", 780.);
    assert!(app.draft.editing.is_none());
    assert!(!app.draft.creating_channel);
}

#[test]
fn command_editor_opens_from_list_and_cancel_does_not_save() {
    let mut app = owner();
    app.width = 760.;
    click_in_window(&mut app, "Commands", 540.);
    assert!(app.pane == Pane::Commands);
    app.slash.settings = slash::Load::Ready(vec![]);
    click_in_window(&mut app, "New command", 540.);
    assert!(app.slash.creating);
    drop(app.update(Message::Slash(slash::Event::Name("welcome".into()))));
    click_in_window(&mut app, "Cancel", 780.);
    assert!(!app.slash.creating);
    assert!(app.slash.editor.name.is_empty());
    assert!(!app.slash.busy);
}

#[test]
fn add_community_keeps_name_and_invitation_separate() {
    let mut app = owner();
    click_in_window(&mut app, "Create or join", 780.);
    assert!(app.pane == Pane::JoinCommunity);
    drop(app.update(Message::AdminField(AdminField::Community, "Weekend".into())));
    click_in_window(&mut app, "Use invite", 780.);
    assert!(app.draft.use_invite);
    assert!(app.draft.invitation.is_empty());
    click_in_window(&mut app, "Create new", 780.);
    assert!(!app.draft.use_invite);
    assert_eq!(app.draft.community, "Weekend");
}

#[test]
fn membership_opens_the_confirmed_community_after_a_fresh_catalog() {
    for role in [Role::Owner, Role::Member] {
        let mut app = owner();
        app.pane = Pane::JoinCommunity;
        let stale = app.account.as_ref().unwrap().catalog.clone();
        let mut fresh = stale.clone();
        let mut target = fresh.communities[0].clone();
        let id = Uuid::new_v4();
        target.id = id;
        target.role = role;
        fresh.communities.push(target);
        let revision = app.catalog_revision;
        drop(app.update(Message::Changed(app.generation, Ok(ViewData::Entered(id)))));
        drop(app.update(Message::Catalog(app.generation, revision, Ok(stale))));
        assert_ne!(app.community, Some(id));
        drop(app.update(Message::Catalog(
            app.generation,
            app.catalog_revision,
            Ok(fresh),
        )));
        assert_eq!(app.community, Some(id));
        assert!(
            app.pane
                == if role == Role::Owner {
                    Pane::Channels
                } else {
                    Pane::Chat
                }
        );
    }
}

#[test]
fn wrong_community_invite_is_not_exposed_and_reads_do_not_unlock_writes() {
    let mut app = owner();
    let id = app.community.unwrap();
    app.pane = Pane::Members;
    click_in_window(&mut app, "Create invite", 780.);
    assert!(app.remote_busy);
    drop(app.update(Message::RemoteDone(
        app.generation,
        Ok(ViewData::Manage(id, vec![], vec![])),
    )));
    assert!(app.remote_busy);
    drop(app.update(Message::Changed(
        app.generation,
        Ok(ViewData::Invitation(
            Uuid::new_v4(),
            Invitation {
                id: Uuid::new_v4(),
                token: Some("sample".into()),
                status: "active".into(),
                expires_at: 100,
            },
        )),
    )));
    assert!(app.issued.is_none());
    assert!(!app.remote_busy);
}

#[test]
fn audio_preferences_do_not_start_capture_and_hold_key_is_independent() {
    let mut app = owner();
    app.pane = Pane::Preferences;
    let original = app.prefs.noise;
    click_in_window(&mut app, "Noise suppression", 780.);
    assert_ne!(app.prefs.noise, original);
    assert!(!app.prefs.push_to_talk);
    drop(app.update(Message::AdminField(AdminField::Shortcut, "F9".into())));
    click_in_window(&mut app, "Apply key", 780.);
    assert_eq!(app.prefs.shortcut, "F9");
    assert!(!app.prefs.push_to_talk);
    click_in_window(&mut app, "Push-to-talk", 780.);
    assert!(app.prefs.push_to_talk);
    assert!(app.call.is_none());
}

#[test]
fn audio_tests_are_blocked_inside_calls_or_with_the_selected_device_off() {
    use relay_media_server::devices::TestKind;

    let mut app = tests::voice_room();
    app.pane = Pane::Preferences;
    drop(app.update(Message::StartAudioTest(TestKind::Microphone)));
    assert!(app.audio_test.is_none());

    let mut app = owner();
    app.pane = Pane::Preferences;
    app.prefs.input = "Off".into();
    app.prefs.output = "Off".into();
    drop(app.update(Message::StartAudioTest(TestKind::Microphone)));
    drop(app.update(Message::StartAudioTest(TestKind::Output)));
    assert!(app.audio_test.is_none());
}

#[test]
fn changing_audio_settings_during_a_call_leaves_capture_closed() {
    let mut app = tests::voice_room();
    assert!(!app.call.as_ref().unwrap().microphone);
    drop(app.update(Message::Pane(Pane::Preferences)));
    drop(app.update(Message::Pref(Pref::Input("System microphone".into()))));
    drop(app.update(Message::Pref(Pref::Echo(true))));
    assert!(!app.call.as_ref().unwrap().microphone);
}

#[test]
fn shortcut_directory_restores_previous_binding_on_cancel() {
    use crate::voice_shortcuts::Action;
    let mut app = owner();
    app.pane = Pane::Preferences;
    app.width = 760.;
    click_in_window(&mut app, "Shortcuts", 540.);
    click_in_window(&mut app, "Toggle mute", 540.);
    click_in_window(&mut app, "Clear", 780.);
    assert!(app.voice_shortcut_editor.draft.shortcut.is_empty());
    click_in_window(&mut app, "Cancel", 780.);
    assert!(!app.voice_shortcut_editor.open);
    assert_eq!(
        app.prefs.voice_shortcuts.get(Action::Mute).shortcut,
        "Ctrl+M"
    );
    click_in_window(&mut app, "Toggle deafen", 540.);
    click_in_window(&mut app, "Record", 540.);
    assert!(app.voice_shortcut_editor.recording);
    click_in_window(&mut app, "Appearance", 540.);
    assert!(!app.voice_shortcut_editor.recording);
}

#[test]
fn clicking_the_keys_records_a_replacement_and_waits_for_save() {
    use crate::voice_shortcuts::Action;
    for width in [760., 1156.] {
        let mut app = owner();
        app.width = width;
        app.pane = Pane::Shortcuts;
        click_in_window(&mut app, "Toggle mute", 540.);
        click_in_window(&mut app, "M", 540.);
        assert!(app.voice_shortcut_editor.recording);
        drop(app.update(Message::VoiceShortcut("F9".parse().unwrap())));
        assert_eq!(
            app.prefs.voice_shortcuts.get(Action::Mute).shortcut,
            "Ctrl+M"
        );
        click_in_window(&mut app, "Save shortcut", 540.);
        assert!(!app.voice_shortcut_editor.open);
        assert_eq!(app.prefs.voice_shortcuts.get(Action::Mute).shortcut, "F9");
    }
}

#[test]
fn theme_selection_scale_reset_and_motion_are_independent() {
    let mut app = owner();
    app.pane = Pane::Appearance;
    app.prefs.dark = false;
    app.prefs.scale = 115;
    click_in_window(&mut app, "Dusk", 780.);
    assert!(app.prefs.dark);
    assert_eq!(app.prefs.scale, 115);
    click_in_window(&mut app, "Reset", 780.);
    assert_eq!(app.prefs.scale, 100);
    click_in_window(&mut app, "Reduce motion", 780.);
    assert!(!app.prefs.reduce_motion);
    assert!(app.prefs.dark);
}

#[cfg(windows)]
#[test]
fn desktop_overlay_keeps_its_selected_corner_when_switched_off() {
    let mut app = owner();
    app.pane = Pane::Appearance;
    click_in_window(&mut app, "Desktop", 780.);
    click_in_window(&mut app, "Show participants over games", 780.);
    assert!(app.prefs.overlay.enabled);
    drop(app.update(Message::Pref(Pref::OverlayCorner(
        crate::overlay::Corner::BottomLeft,
    ))));
    click_in_window(&mut app, "Show participant cameras", 780.);
    assert!(app.prefs.overlay.cameras);
    click_in_window(&mut app, "Show participants over games", 780.);
    assert!(!app.prefs.overlay.enabled);
    assert_eq!(app.prefs.overlay.corner, crate::overlay::Corner::BottomLeft);
}

#[test]
fn revoking_another_session_requires_confirmation() {
    use relay_client_sdk::control::Session;
    let mut app = owner();
    app.pane = Pane::Sessions;
    let current = Uuid::new_v4();
    let other = Uuid::new_v4();
    app.sessions = Some(Sessions {
        current,
        sessions: [current, other]
            .map(|id| Session {
                id,
                expires_at: 1_800_000_000,
            })
            .into(),
    });
    click_in_window(&mut app, "Revoke", 780.);
    assert!(matches!(app.confirmation,Some(remote::Change::RevokeSession(id)) if id == other));
    assert!(!app.remote_busy);
}
