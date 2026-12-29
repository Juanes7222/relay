use iced::Task;

use crate::voice_shortcuts::{Action, Binding, Chord};

use super::{App, Message, Pane, Pref};

#[derive(Clone)]
pub enum Edit {
    Select(Action),
    Shortcut(String),
    Global(bool),
    Record,
    Clear,
    Reset,
    Apply,
}

pub struct Editor {
    pub action: Action,
    pub draft: Binding,
    pub recording: bool,
    pub error: Option<&'static str>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            action: Action::Mute,
            draft: Action::Mute.binding(),
            recording: false,
            error: None,
        }
    }
}

impl App {
    pub(super) fn restore_voice_shortcuts(&mut self) {
        self.select_shortcut(Action::Mute);
        if let Some(platform) = &self.platform {
            for action in Action::ALL {
                let binding = self.prefs.voice_shortcuts.get(action);
                if binding.global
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
        if self.pane == Pane::Preferences && self.voice_shortcut_editor.recording {
            self.voice_shortcut_editor.draft.shortcut = chord.to_string();
            self.voice_shortcut_editor.recording = false;
            return Task::none();
        }
        if let Some(action) = self.prefs.voice_shortcuts.find_shortcut(chord)
            && !self.global_voice_shortcut(action)
        {
            return self.run_voice_shortcut(action);
        }
        Task::none()
    }

    pub(super) fn run_voice_shortcut(&mut self, action: Action) -> Task<Message> {
        if self.call.is_none() || self.quitting {
            return Task::none();
        }
        let message = match action {
            Action::Mute => Message::Mute,
            Action::Deafen => Message::Deafen,
            Action::Microphone => Message::Mic,
            Action::PushToTalk => Message::Pref(Pref::PushToTalk(!self.prefs.push_to_talk)),
            Action::Disconnect => Message::Leave,
        };
        self.update_inner(message)
    }

    fn select_shortcut(&mut self, action: Action) {
        self.voice_shortcut_editor = Editor {
            action,
            draft: self.prefs.voice_shortcuts.get(action).clone(),
            recording: false,
            error: None,
        };
    }

    pub(super) fn edit_voice_shortcut(&mut self, edit: Edit) -> Task<Message> {
        let editor = &mut self.voice_shortcut_editor;
        editor.error = None;
        let was_recording = std::mem::replace(&mut editor.recording, false);
        match edit {
            Edit::Select(action) => self.select_shortcut(action),
            Edit::Shortcut(value) => editor.draft.shortcut = value,
            Edit::Global(value) => editor.draft.global = value,
            Edit::Record => editor.recording = !was_recording,
            Edit::Clear => {
                editor.draft.shortcut.clear();
                editor.draft.global = false;
            }
            Edit::Reset => editor.draft = editor.action.binding(),
            Edit::Apply => match self.apply_voice_shortcut() {
                Ok(()) => return self.save_prefs(),
                Err(error) => self.voice_shortcut_editor.error = Some(error),
            },
        }
        Task::none()
    }

    fn apply_voice_shortcut(&mut self) -> Result<(), &'static str> {
        let action = self.voice_shortcut_editor.action;
        let mut binding = self.voice_shortcut_editor.draft.clone();
        if binding.shortcut.trim().is_empty() {
            binding.shortcut.clear();
            binding.global = false;
        } else {
            let chord: Chord = binding.shortcut.parse()?;
            if self
                .prefs
                .voice_shortcuts
                .find_shortcut(chord)
                .is_some_and(|assigned| assigned != action)
            {
                return Err("That shortcut is assigned to another call control.");
            }
            if self.prefs.shortcut.parse() == Ok(chord) {
                return Err("That shortcut is assigned to hold-to-talk.");
            }
            binding.shortcut = chord.to_string();
        }
        let global = binding.global.then_some(binding.shortcut.as_str());
        if let Some(platform) = &self.platform {
            platform.configure_voice_shortcut(action, global)?;
        } else if binding.global {
            return Err("Global shortcuts are unavailable.");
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
        let replacement = "Ctrl+Alt+K".parse().unwrap();
        update(&mut app, Message::Pane(Pane::Preferences));
        update(&mut app, Message::EditVoiceShortcut(Edit::Record));
        update(&mut app, Message::VoiceShortcut(replacement));
        assert!(!app.call.as_ref().unwrap().muted);
        assert_eq!(app.voice_shortcut_editor.draft.shortcut, "Ctrl+Alt+K");

        update(&mut app, Message::EditVoiceShortcut(Edit::Apply));
        update(&mut app, Message::VoiceShortcut(original));
        assert!(!app.call.as_ref().unwrap().muted);
        update(&mut app, Message::VoiceShortcut(replacement));
        assert!(app.call.as_ref().unwrap().muted);
    }

    #[test]
    fn duplicate_and_hold_to_talk_bindings_keep_the_previous_shortcut() {
        let mut app = App::new(None);
        for shortcut in ["shift+control+d", "f8"] {
            update(
                &mut app,
                Message::EditVoiceShortcut(Edit::Shortcut(shortcut.into())),
            );
            update(&mut app, Message::EditVoiceShortcut(Edit::Apply));
            assert!(app.voice_shortcut_editor.error.is_some());
            assert_eq!(
                app.prefs.voice_shortcuts.get(Action::Mute).shortcut,
                "Ctrl+M"
            );
        }
    }

    #[test]
    fn optional_disconnect_shortcut_ends_the_active_call() {
        let mut app = crate::model::tests::voice_room();
        update(
            &mut app,
            Message::EditVoiceShortcut(Edit::Select(Action::Disconnect)),
        );
        update(
            &mut app,
            Message::EditVoiceShortcut(Edit::Shortcut("Ctrl+Alt+L".into())),
        );
        update(&mut app, Message::EditVoiceShortcut(Edit::Apply));
        let chord = "Ctrl+Alt+L".parse().unwrap();
        update(&mut app, Message::VoiceShortcut(chord));
        assert!(app.call.is_none());
        update(&mut app, Message::VoiceShortcut(chord));
        assert!(app.error.is_none());
    }
}
