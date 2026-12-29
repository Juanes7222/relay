use std::sync::Arc;

use relay_media_server::devices::AudioControls;
use tokio::sync::mpsc;

use crate::voice_shortcuts;

pub fn icon_rgba() -> Vec<u8> {
    let mut pixels = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32 {
        for x in 0..32 {
            let mut pixel = [29, 28, 35, 255];
            for (center, height, color) in [
                (7., 4., [255, 129, 123, 255]),
                (16., 11., [255, 155, 109, 255]),
                (25., 6., [255, 197, 128, 255]),
            ] {
                let dy = y as f32 - 15.5;
                let dx = x as f32 - center + dy * 0.27;
                if dx.hypot((dy.abs() - height).max(0.)) < 3.25 {
                    pixel = color;
                }
            }
            pixels.extend_from_slice(&pixel);
        }
    }
    pixels
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Show,
    Quit,
    #[cfg(windows)]
    VoiceShortcut {
        call_id: u64,
        action: voice_shortcuts::Action,
    },
    #[cfg(windows)]
    RecordVoiceShortcut(voice_shortcuts::Action),
    #[cfg(windows)]
    RecordHoldToTalk,
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::{
        collections::HashMap,
        sync::{Mutex, Weak},
    };

    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem},
    };

    #[derive(Default)]
    struct Shortcut {
        current: Option<HotKey>,
        target: Option<Weak<AudioControls>>,
        pressed: bool,
        call_id: Option<u64>,
        voice_keys: HashMap<voice_shortcuts::Action, HotKey>,
        recording: bool,
    }

    pub struct Platform {
        tray: Option<TrayIcon>,
        keys: Option<GlobalHotKeyManager>,
        shortcut: Arc<Mutex<Shortcut>>,
    }

    impl Platform {
        pub fn new(actions: mpsc::Sender<Action>) -> Self {
            let tray = build_tray(actions.clone()).ok();
            let shortcut = Arc::new(Mutex::new(Shortcut::default()));
            let handler = shortcut.clone();
            GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                let Ok(mut shortcut) = handler.lock() else {
                    return;
                };
                if shortcut.recording {
                    if event.state == HotKeyState::Pressed {
                        let captured = if shortcut.current.is_some_and(|key| key.id() == event.id) {
                            Some(Action::RecordHoldToTalk)
                        } else {
                            shortcut
                                .voice_keys
                                .iter()
                                .find(|(_, key)| key.id() == event.id)
                                .map(|(&action, _)| Action::RecordVoiceShortcut(action))
                        };
                        if let Some(captured) = captured {
                            let _ = actions.try_send(captured);
                        }
                    }
                    return;
                }
                if shortcut.current.is_some_and(|key| key.id() == event.id) {
                    let pressed = event.state == HotKeyState::Pressed;
                    if pressed != shortcut.pressed {
                        shortcut.pressed = pressed;
                        if let Some(target) = shortcut.target.as_ref().and_then(Weak::upgrade) {
                            target.set_talk_key(pressed);
                        }
                    }
                } else if event.state == HotKeyState::Pressed
                    && let Some(call_id) = shortcut.call_id
                    && let Some((&action, _)) = shortcut
                        .voice_keys
                        .iter()
                        .find(|(_, key)| key.id() == event.id)
                {
                    let _ = actions.try_send(Action::VoiceShortcut { call_id, action });
                }
            }));
            Self {
                tray,
                keys: GlobalHotKeyManager::new().ok(),
                shortcut,
            }
        }

        pub fn record_voice_shortcut(&self, recording: bool) {
            if let Ok(mut state) = self.shortcut.lock()
                && state.recording != recording
            {
                state.recording = recording;
                state.pressed = false;
                if let Some(controls) = state.target.as_ref().and_then(Weak::upgrade) {
                    controls.set_talk_key(false);
                }
            }
        }

        pub fn supports_tray(&self) -> bool {
            self.tray.is_some()
        }

        pub fn target(&self, target: Option<(u64, &Arc<AudioControls>)>) {
            if let Ok(mut shortcut) = self.shortcut.lock() {
                if let Some(previous) = shortcut.target.as_ref().and_then(Weak::upgrade) {
                    previous.set_talk_key(false);
                }
                shortcut.call_id = target.map(|(id, _)| id);
                shortcut.target = target.map(|(_, controls)| Arc::downgrade(controls));
                // A held key must be released before it can activate a new call.
            }
        }

        pub fn has_global_voice_shortcut(&self, action: voice_shortcuts::Action) -> bool {
            self.shortcut
                .lock()
                .is_ok_and(|state| state.voice_keys.contains_key(&action))
        }

        pub fn configure_voice_shortcut(
            &self,
            action: voice_shortcuts::Action,
            binding: Option<&str>,
        ) -> Result<(), &'static str> {
            let mut state = self
                .shortcut
                .lock()
                .map_err(|_| "Global shortcuts are unavailable.")?;
            let previous = state.voice_keys.get(&action).copied();
            let next = binding
                .map(str::parse::<HotKey>)
                .transpose()
                .map_err(|_| "That global shortcut is invalid.")?;
            if previous == next {
                return Ok(());
            }
            if next.is_some_and(|key| {
                state.current.is_some_and(|talk| talk.id() == key.id())
                    || state
                        .voice_keys
                        .values()
                        .any(|registered| registered.id() == key.id())
            }) {
                return Err("That shortcut is assigned to another Relay control.");
            }
            let keys = self
                .keys
                .as_ref()
                .ok_or("Global shortcuts are unavailable.")?;
            if let Some(next) = next {
                keys.register(next).map_err(
                    |_| "That global shortcut is already in use or reserved by Windows.",
                )?;
            }
            if let Some(previous) = previous
                && keys.unregister(previous).is_err()
            {
                if let Some(next) = next {
                    let _ = keys.unregister(next);
                }
                return Err("Could not release the previous global shortcut.");
            }
            if let Some(key) = next {
                state.voice_keys.insert(action, key);
            } else {
                state.voice_keys.remove(&action);
            }
            Ok(())
        }

        pub fn configure(&self, enabled: bool, key: &str) -> Result<(), &'static str> {
            let keys = self
                .keys
                .as_ref()
                .ok_or("Global shortcuts are unavailable.")?;
            let mut shortcut = self
                .shortcut
                .lock()
                .map_err(|_| "Global shortcuts are unavailable.")?;
            let next = enabled
                .then(|| key.parse::<HotKey>())
                .transpose()
                .map_err(|_| "Enter a shortcut such as F8 or Ctrl+Shift+F8.")?;
            if next.is_some_and(|key| {
                shortcut
                    .voice_keys
                    .values()
                    .any(|binding| binding.id() == key.id())
            }) {
                return Err("That shortcut is assigned to a call control.");
            }
            if let Some(previous) = shortcut.current.take() {
                let _ = keys.unregister(previous);
            }
            shortcut.pressed = false;
            if let Some(target) = shortcut.target.as_ref().and_then(Weak::upgrade) {
                target.set_talk_key(false);
            }
            if let Some(key) = next {
                keys.register(key)
                    .map_err(|_| "That shortcut is already in use. Choose another.")?;
                shortcut.current = Some(key);
            }
            Ok(())
        }
    }

    fn build_tray(actions: mpsc::Sender<Action>) -> anyhow::Result<TrayIcon> {
        let menu = Menu::new();
        let show = MenuItem::new("Show Relay", true, None);
        let quit = MenuItem::new("Quit Relay", true, None);
        menu.append_items(&[&show, &quit])?;
        let show_id = show.id().clone();
        let quit_id = quit.id().clone();
        let menu_actions = actions.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if event.id == show_id {
                let _ = menu_actions.try_send(Action::Show);
            }
            if event.id == quit_id {
                let _ = menu_actions.try_send(Action::Quit);
            }
        })));
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                let _ = actions.try_send(Action::Show);
            }
        }));
        let rgba = icon_rgba();
        Ok(TrayIconBuilder::new()
            .with_tooltip("Relay")
            .with_icon(Icon::from_rgba(rgba, 32, 32)?)
            .with_menu_on_left_click(false)
            .with_menu(Box::new(menu))
            .build()?)
    }

    pub fn notify() {
        let _ = notify_rust::Notification::new()
            .summary("Relay")
            .body("New message in your open Relay channel.")
            .show();
    }
}

#[cfg(not(windows))]
mod native {
    use super::*;
    pub struct Platform;
    impl Platform {
        pub fn new(actions: mpsc::Sender<Action>) -> Self {
            let _ = (Action::Show, Action::Quit, actions);
            Self
        }
        pub fn supports_tray(&self) -> bool {
            false
        }
        pub fn target(&self, _: Option<(u64, &Arc<AudioControls>)>) {}
        pub fn record_voice_shortcut(&self, _: bool) {}
        pub fn has_global_voice_shortcut(&self, _: voice_shortcuts::Action) -> bool {
            false
        }
        pub fn configure_voice_shortcut(
            &self,
            _: voice_shortcuts::Action,
            binding: Option<&str>,
        ) -> Result<(), &'static str> {
            if binding.is_some() {
                Err("Global shortcuts are currently available on Windows.")
            } else {
                Ok(())
            }
        }
        pub fn configure(&self, enabled: bool, _: &str) -> Result<(), &'static str> {
            if enabled {
                Err("Global shortcuts are currently available on Windows.")
            } else {
                Ok(())
            }
        }
    }
    pub fn notify() {}
}

pub use native::{Platform, notify};

#[cfg(windows)]
pub(crate) use keyboard::{shortcut_symbol, shortcut_symbol_label};

#[cfg(windows)]
#[allow(unsafe_code)]
mod keyboard {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MAPVK_VK_TO_CHAR, MAPVK_VSC_TO_VK_EX, MapVirtualKeyW, VK_OEM_1, VK_OEM_2, VK_OEM_3,
        VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_102, VK_OEM_COMMA, VK_OEM_MINUS,
        VK_OEM_PERIOD, VK_OEM_PLUS,
    };

    // These virtual keys are the ones used by global-hotkey for these names.
    const OEM_KEYS: &[(u16, &str)] = &[
        (VK_OEM_1, "Semicolon"),
        (VK_OEM_2, "Slash"),
        (VK_OEM_3, "Backquote"),
        (VK_OEM_4, "BracketLeft"),
        (VK_OEM_5, "Backslash"),
        (VK_OEM_6, "BracketRight"),
        (VK_OEM_7, "Quote"),
        (VK_OEM_102, "IntlBackslash"),
        (VK_OEM_COMMA, "Comma"),
        (VK_OEM_MINUS, "Minus"),
        (VK_OEM_PERIOD, "Period"),
        (VK_OEM_PLUS, "Equal"),
    ];

    pub(crate) fn shortcut_symbol(scan: u32, _: &'static str) -> Option<&'static str> {
        // Translate on the UI thread using the active keyboard layout. This API takes no pointers.
        let vk = unsafe { MapVirtualKeyW(scan, MAPVK_VSC_TO_VK_EX) };
        OEM_KEYS
            .iter()
            .find(|(key, _)| u32::from(*key) == vk)
            .map(|(_, name)| *name)
    }

    pub(crate) fn shortcut_symbol_label(name: &str) -> Option<char> {
        let (vk, _) = OEM_KEYS.iter().find(|(_, key)| *key == name)?;
        // Mask off the dead-key flag. This lookup does not alter keyboard state.
        let value = unsafe { MapVirtualKeyW(u32::from(*vk), MAPVK_VK_TO_CHAR) };
        char::from_u32(value & 0xffff).filter(|symbol| !symbol.is_control())
    }
}

#[cfg(not(windows))]
pub(crate) fn shortcut_symbol(_: u32, name: &'static str) -> Option<&'static str> {
    Some(name)
}

#[cfg(not(windows))]
pub(crate) fn shortcut_symbol_label(_: &str) -> Option<char> {
    None
}
