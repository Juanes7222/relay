use iced::Task;
use relay_media_server::video::SourceKind;

use crate::{
    platform,
    video::{Action as Video, Panel, SourceGroup},
    voice_shortcuts::{Action, Binding, Chord},
};

use super::{App, Message, Pane, Pref};

#[derive(Clone)]
pub enum Edit {
    Select(Action),
    Cancel,
    Record,
    Clear,
    Reset,
    Apply,
}

pub struct Editor {
    pub open: bool,
    pub action: Action,
    pub draft: Binding,
    pub recording: bool,
    pub captured: bool,
    pub modifiers: iced::keyboard::Modifiers,
    pub error: Option<String>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            open: false,
            action: Action::Mute,
            draft: Action::Mute.binding(),
            recording: false,
            captured: false,
            modifiers: iced::keyboard::Modifiers::empty(),
            error: None,
        }
    }
}

impl App {
    pub(super) fn restore_voice_shortcuts(&mut self) {
        self.select_shortcut(Action::Mute);
        if let Some(platform) = &self.platform {
            for &action in Action::ALL {
                let binding = self.prefs.voice_shortcuts.get(action);
                if cfg!(windows)
                    && !binding.shortcut.is_empty()
                    && let Err(error) =
                        platform.configure_voice_shortcut(action, Some(&binding.shortcut))
                {
                    self.error = Some(format!("{}: {error}", action.label()));
                }
            }
        }
    }

    pub(crate) fn global_voice_shortcut(&self, action: Action) -> bool {
        self.platform
            .as_ref()
            .is_some_and(|platform| platform.has_global_voice_shortcut(action))
    }

    pub(super) fn focused_voice_shortcut(&mut self, chord: Chord) -> Task<Message> {
        if self.pane == Pane::Shortcuts && self.voice_shortcut_editor.recording {
            self.capture_voice_shortcut(chord);
            return Task::none();
        }
        if let Some(action) = self.prefs.voice_shortcuts.find_shortcut(chord)
            && !self.global_voice_shortcut(action)
        {
            return self.run_voice_shortcut(action);
        }
        Task::none()
    }

    pub(super) fn capture_voice_shortcut(&mut self, chord: Chord) {
        let action = self.voice_shortcut_editor.action;
        match self.validate_voice_shortcut(action, chord) {
            Ok(()) => {
                self.voice_shortcut_editor.draft.shortcut = chord.to_string();
                self.voice_shortcut_editor.recording = false;
                self.voice_shortcut_editor.captured = true;
                self.voice_shortcut_editor.error = None;
            }
            Err(error) => self.voice_shortcut_editor.error = Some(error),
        }
    }

    pub(super) fn run_voice_shortcut(&mut self, action: Action) -> Task<Message> {
        let Some(call) = self.call.as_ref().filter(|_| !self.quitting) else {
            return Task::none();
        };
        let message = match action {
            Action::Mute => Message::Mute,
            Action::Deafen => Message::Deafen,
            Action::Microphone => Message::Mic,
            Action::PushToTalk => Message::Pref(Pref::PushToTalk(!self.prefs.push_to_talk)),
            Action::Disconnect => Message::Leave,
            Action::StopScreenShare => Message::Video(Video::Stop(SourceKind::Screen)),
            Action::ToggleCamera => {
                let video = &call.video;
                if video.request.capture[SourceKind::Camera.index()].is_some() {
                    Message::Video(Video::Stop(SourceKind::Camera))
                } else if !video.available || call.status != "Connected" {
                    self.error =
                        Some("Camera controls are available when the call is connected.".into());
                    return Task::none();
                } else if video.can_resume_camera() {
                    Message::Video(Video::ResumeCamera)
                } else {
                    if video.panel == Panel::Sources(SourceGroup::Camera)
                        && self.pane == Pane::Voice
                        && !self.hidden
                        && !self.minimized
                    {
                        return Task::none();
                    }
                    let id = call.handle.id;
                    self.pane = Pane::Voice;
                    self.show_communities = false;
                    self.confirmation = None;
                    self.menu.target = None;
                    let show = self.update_inner(Message::Platform(platform::Action::Show));
                    return show.chain(Task::done(Message::OpenShortcutCamera(id)));
                }
            }
            #[cfg(windows)]
            Action::ToggleOverlay => {
                Message::Pref(Pref::OverlayEnabled(!self.prefs.overlay.enabled))
            }
            #[cfg(not(windows))]
            Action::ToggleOverlay => return Task::none(),
        };
        self.update_inner(message)
    }

    fn select_shortcut(&mut self, action: Action) {
        self.voice_shortcut_editor = Editor {
            open: false,
            action,
            draft: self.prefs.voice_shortcuts.get(action).clone(),
            recording: false,
            captured: false,
            modifiers: self.voice_shortcut_editor.modifiers,
            error: None,
        };
    }

    pub(super) fn edit_voice_shortcut(&mut self, edit: Edit) -> Task<Message> {
        let editor = &mut self.voice_shortcut_editor;
        editor.error = None;
        let was_recording = std::mem::replace(&mut editor.recording, false);
        match edit {
            Edit::Select(action) => {
                self.select_shortcut(action);
                self.voice_shortcut_editor.open = true;
                return super::settings_top();
            }
            Edit::Cancel => {
                let action = editor.action;
                self.select_shortcut(action);
                return super::settings_top();
            }
            Edit::Record => editor.recording = !was_recording,
            Edit::Clear => {
                editor.captured = false;
                editor.draft.shortcut.clear();
            }
            Edit::Reset => {
                editor.captured = false;
                editor.draft = editor.action.binding();
            }
            Edit::Apply => match self.apply_voice_shortcut() {
                Ok(()) => {
                    self.voice_shortcut_editor.open = false;
                    return Task::batch([self.save_prefs(), super::settings_top()]);
                }
                Err(error) => self.voice_shortcut_editor.error = Some(error),
            },
        }
        Task::none()
    }

    fn validate_voice_shortcut(&self, action: Action, chord: Chord) -> Result<(), String> {
        let owner = match self.prefs.voice_shortcuts.find_shortcut(chord) {
            Some(assigned) if assigned != action => assigned.label(),
            _ if self.prefs.shortcut.parse() == Ok(chord) => "hold-to-talk",
            _ => return Ok(()),
        };
        let shortcut = chord
            .to_string()
            .split('+')
            .map(crate::voice_shortcuts::keycap)
            .collect::<Vec<_>>()
            .join(" + ");
        Err(format!(
            "{shortcut} is used by {owner}. Try another combination."
        ))
    }

    fn apply_voice_shortcut(&mut self) -> Result<(), String> {
        let action = self.voice_shortcut_editor.action;
        let mut binding = self.voice_shortcut_editor.draft.clone();
        if binding.shortcut.trim().is_empty() {
            binding.shortcut.clear();
        } else {
            let chord: Chord = binding.shortcut.parse()?;
            self.validate_voice_shortcut(action, chord)?;
            binding.shortcut = chord.to_string();
        }
        binding.global = cfg!(windows);
        let global =
            (cfg!(windows) && !binding.shortcut.is_empty()).then_some(binding.shortcut.as_str());
        if let Some(platform) = &self.platform {
            platform.configure_voice_shortcut(action, global)?;
        }
        self.prefs.voice_shortcuts.set(action, binding.clone());
        self.voice_shortcut_editor.draft = binding;
        self.prefs_dirty = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(app: &mut App, message: Message) {
        drop(app.update(message));
    }

    #[test]
    fn default_shortcuts_gate_the_active_call_audio() {
        let mut app = crate::model::tests::voice_room();
        let controls = app.call.as_ref().unwrap().handle.controls.clone();
        controls.set_connected(true);
        assert!(controls.can_transmit());

        update(&mut app, Message::VoiceShortcut("Ctrl+M".parse().unwrap()));
        assert!(app.call.as_ref().unwrap().muted);
        assert!(!controls.can_transmit());

        update(
            &mut app,
            Message::VoiceShortcut("Ctrl+Shift+D".parse().unwrap()),
        );
        update(&mut app, Message::VoiceShortcut("Ctrl+M".parse().unwrap()));
        assert!(app.call.as_ref().unwrap().deafened);
        assert!(!controls.can_transmit());

        update(
            &mut app,
            Message::VoiceShortcut("Ctrl+Shift+D".parse().unwrap()),
        );
        assert!(controls.can_transmit());
        assert!(!app.call.as_ref().unwrap().microphone);
    }

    #[test]
    fn recording_and_rebinding_does_not_toggle_the_call_until_used() {
        let mut app = crate::model::tests::voice_room();
        let original = "Ctrl+M".parse().unwrap();
        use iced::keyboard::{
            Key, Modifiers,
            key::{Code, Physical},
        };

        let replacement = Chord::from_key(
            &Key::Character("|".into()),
            Physical::Code(Code::IntlBackslash),
            Modifiers::CTRL,
        )
        .unwrap();
        #[cfg(windows)]
        assert!(
            replacement
                .to_string()
                .parse::<global_hotkey::hotkey::HotKey>()
                .is_ok()
        );
        update(&mut app, Message::Pane(Pane::Shortcuts));
        update(
            &mut app,
            Message::EditVoiceShortcut(Edit::Select(Action::Mute)),
        );
        update(&mut app, Message::EditVoiceShortcut(Edit::Record));
        update(&mut app, Message::VoiceShortcut(replacement));
        assert!(!app.call.as_ref().unwrap().muted);
        assert_eq!(
            app.voice_shortcut_editor.draft.shortcut,
            replacement.to_string()
        );
        assert_eq!(
            app.prefs.voice_shortcuts.get(Action::Mute).shortcut,
            "Ctrl+M"
        );
        assert!(!app.voice_shortcut_editor.recording);

        update(&mut app, Message::EditVoiceShortcut(Edit::Apply));
        update(&mut app, Message::VoiceShortcut(original));
        assert!(!app.call.as_ref().unwrap().muted);
        update(&mut app, Message::VoiceShortcut(replacement));
        assert!(app.call.as_ref().unwrap().muted);
    }

    #[test]
    fn duplicate_and_hold_to_talk_bindings_keep_the_previous_shortcut() {
        let mut app = App::new(None);
        update(&mut app, Message::Pane(Pane::Shortcuts));
        update(
            &mut app,
            Message::EditVoiceShortcut(Edit::Select(Action::Mute)),
        );
        update(&mut app, Message::EditVoiceShortcut(Edit::Record));
        for (shortcut, owner) in [("shift+control+d", "Toggle deafen"), ("f8", "hold-to-talk")] {
            update(&mut app, Message::VoiceShortcut(shortcut.parse().unwrap()));
            assert!(app.voice_shortcut_editor.recording);
            assert!(
                app.voice_shortcut_editor
                    .error
                    .as_deref()
                    .unwrap()
                    .contains(owner)
            );
            assert_eq!(
                app.prefs.voice_shortcuts.get(Action::Mute).shortcut,
                "Ctrl+M"
            );
        }
        update(&mut app, Message::Dismiss);
        assert!(!app.voice_shortcut_editor.recording);
        assert!(app.voice_shortcut_editor.error.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn registered_shortcut_is_captured_instead_of_running_while_recording() {
        let mut app = crate::model::tests::voice_room();
        update(&mut app, Message::Pane(Pane::Shortcuts));
        update(
            &mut app,
            Message::EditVoiceShortcut(Edit::Select(Action::Mute)),
        );
        update(&mut app, Message::EditVoiceShortcut(Edit::Record));
        update(
            &mut app,
            Message::Platform(platform::Action::RecordVoiceShortcut(Action::Deafen)),
        );
        assert!(app.voice_shortcut_editor.recording);
        assert!(app.voice_shortcut_editor.error.is_some());
        assert!(!app.call.as_ref().unwrap().deafened);

        update(
            &mut app,
            Message::Platform(platform::Action::RecordVoiceShortcut(Action::Mute)),
        );
        assert!(!app.voice_shortcut_editor.recording);
        assert!(app.voice_shortcut_editor.error.is_none());
        assert_eq!(app.voice_shortcut_editor.draft.shortcut, "Ctrl+M");
        assert!(!app.call.as_ref().unwrap().muted);
    }

    #[test]
    fn optional_disconnect_shortcut_ends_the_active_call() {
        let mut app = crate::model::tests::voice_room();
        update(
            &mut app,
            Message::EditVoiceShortcut(Edit::Select(Action::Disconnect)),
        );
        let chord = "Ctrl+Alt+L".parse().unwrap();
        update(&mut app, Message::Pane(Pane::Shortcuts));
        update(&mut app, Message::EditVoiceShortcut(Edit::Record));
        update(&mut app, Message::VoiceShortcut(chord));
        update(&mut app, Message::EditVoiceShortcut(Edit::Apply));
        update(&mut app, Message::VoiceShortcut(chord));
        assert!(app.call.is_none());
        update(&mut app, Message::VoiceShortcut(chord));
        assert!(app.error.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn screen_stop_clears_the_share_and_its_audio_without_affecting_camera() {
        use crate::video::{
            AudioMode, Selection,
            sharing_tests::{camera, display},
        };

        let mut app = crate::model::tests::voice_room();
        let screen = SourceKind::Screen.index();
        let camera_index = SourceKind::Camera.index();
        let call = app.call.as_mut().unwrap();
        call.video.request.capture[screen] = Some(Selection {
            revision: 1,
            source: display(),
            live: true,
            audio: AudioMode::System,
        });
        call.video.request.capture[camera_index] = Some(Selection {
            revision: 2,
            source: camera(),
            live: true,
            audio: AudioMode::Off,
        });
        app.hidden = true;
        app.sync_call_presentation();
        let chord = "Ctrl+Alt+S".parse().unwrap();
        app.prefs.voice_shortcuts.set(
            Action::StopScreenShare,
            Binding {
                shortcut: "Ctrl+Alt+S".into(),
                global: false,
            },
        );
        update(&mut app, Message::VoiceShortcut(chord));
        let call = app.call.as_ref().unwrap();
        let request = call.handle.video.borrow();
        assert!(request.capture[screen].is_none());
        assert!(request.capture[camera_index].as_ref().unwrap().live);
        assert!(app.hidden);
    }

    #[cfg(windows)]
    #[test]
    fn camera_shortcut_opens_setup_once_and_toggles_the_confirmed_camera_in_background() {
        use crate::video::{
            Event,
            sharing_tests::{camera, frame},
        };

        let mut app = crate::model::tests::voice_room();
        let kind = SourceKind::Camera;
        let index = kind.index();
        let id = app.call.as_ref().unwrap().handle.id;
        update(
            &mut app,
            Message::Call(id, crate::call::Event::Video(Event::Available(true))),
        );
        app.pane = Pane::Chat;
        app.hidden = true;
        drop(app.run_voice_shortcut(Action::ToggleCamera));
        assert!(app.pane == Pane::Voice);
        assert!(!app.hidden);
        assert!(app.call.as_ref().unwrap().video.request.capture[index].is_none());
        app.sync_call_presentation();
        update(&mut app, Message::OpenShortcutCamera(id));
        update(&mut app, Message::VideoSources(id, Ok(vec![camera()])));
        update(&mut app, Message::Video(Video::Pick(camera())));
        let revision = app.call.as_ref().unwrap().video.request.capture[index]
            .as_ref()
            .unwrap()
            .revision;
        update(
            &mut app,
            Message::Call(
                id,
                crate::call::Event::Video(Event::Preview(kind, revision, frame())),
            ),
        );
        update(&mut app, Message::Video(Video::Confirm(kind)));

        app.hidden = true;
        app.pane = Pane::Chat;
        let chord = "Ctrl+Alt+C".parse().unwrap();
        app.prefs.voice_shortcuts.set(
            Action::ToggleCamera,
            Binding {
                shortcut: "Ctrl+Alt+C".into(),
                global: false,
            },
        );
        update(&mut app, Message::VoiceShortcut(chord));
        assert!(app.call.as_ref().unwrap().handle.video.borrow().capture[index].is_none());
        update(&mut app, Message::VoiceShortcut(chord));
        let call = app.call.as_ref().unwrap();
        assert!(
            call.handle.video.borrow().capture[index]
                .as_ref()
                .unwrap()
                .live
        );
        assert!(app.hidden);
        assert!(app.pane == Pane::Chat);
    }

    #[cfg(windows)]
    #[test]
    fn overlay_shortcut_switches_visibility_for_the_active_call() {
        let mut app = crate::model::tests::voice_room();
        app.hidden = true;
        drop(app.run_voice_shortcut(Action::ToggleOverlay));
        assert!(crate::overlay::Scene::for_app(&app).is_some());
        drop(app.run_voice_shortcut(Action::ToggleOverlay));
        assert!(crate::overlay::Scene::for_app(&app).is_none());
        assert!(app.hidden);
    }
}
