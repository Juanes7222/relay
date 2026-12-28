use std::sync::Arc;

use relay_media_server::devices::AudioControls;
use tokio::sync::mpsc;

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
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::sync::{Mutex, Weak};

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
    }

    pub struct Platform {
        tray: Option<TrayIcon>,
        keys: Option<GlobalHotKeyManager>,
        shortcut: Arc<Mutex<Shortcut>>,
    }

    impl Platform {
        pub fn new(actions: mpsc::Sender<Action>) -> Self {
            let tray = build_tray(actions).ok();
            let shortcut = Arc::new(Mutex::new(Shortcut::default()));
            let handler = shortcut.clone();
            GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                let Ok(mut shortcut) = handler.lock() else {
                    return;
                };
                if shortcut.current.is_some_and(|key| key.id() == event.id) {
                    let pressed = event.state == HotKeyState::Pressed;
                    if pressed != shortcut.pressed {
                        shortcut.pressed = pressed;
                        if let Some(target) = shortcut.target.as_ref().and_then(Weak::upgrade) {
                            target.set_talk_key(pressed);
                        }
                    }
                }
            }));
            Self {
                tray,
                keys: GlobalHotKeyManager::new().ok(),
                shortcut,
            }
        }

        pub fn supports_tray(&self) -> bool {
            self.tray.is_some()
        }

        pub fn target(&self, controls: Option<&Arc<AudioControls>>) {
            if let Ok(mut shortcut) = self.shortcut.lock() {
                if let Some(previous) = shortcut.target.as_ref().and_then(Weak::upgrade) {
                    previous.set_talk_key(false);
                }
                shortcut.target = controls.map(Arc::downgrade);
                // A held key must be released before it can activate a new call.
            }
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
            if let Some(previous) = shortcut.current.take() {
                let _ = keys.unregister(previous);
            }
            shortcut.pressed = false;
            if let Some(target) = shortcut.target.as_ref().and_then(Weak::upgrade) {
                target.set_talk_key(false);
            }
            if enabled {
                let key = key
                    .parse::<HotKey>()
                    .map_err(|_| "Enter a shortcut such as F8 or Ctrl+Shift+F8.")?;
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
        pub fn target(&self, _: Option<&Arc<AudioControls>>) {}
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
