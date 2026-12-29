use std::{fmt, str::FromStr};

use iced::keyboard::{Key, Modifiers, key::Named};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Action {
    Mute,
    Deafen,
    Microphone,
    PushToTalk,
    Disconnect,
    StopScreenShare,
    ToggleCamera,
    ToggleOverlay,
}

impl Action {
    pub const ALL: &'static [Self] = &[
        Self::Mute,
        Self::Deafen,
        Self::Microphone,
        Self::PushToTalk,
        Self::Disconnect,
        #[cfg(windows)]
        Self::StopScreenShare,
        #[cfg(windows)]
        Self::ToggleCamera,
        #[cfg(windows)]
        Self::ToggleOverlay,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mute => "Toggle mute",
            Self::Deafen => "Toggle deafen",
            Self::Microphone => "Toggle microphone capture",
            Self::PushToTalk => "Toggle push-to-talk mode",
            Self::Disconnect => "Leave the call",
            Self::StopScreenShare => "Stop sharing screen",
            Self::ToggleCamera => "Toggle camera",
            Self::ToggleOverlay => "Toggle game overlay",
        }
    }

    pub fn binding(self) -> Binding {
        let shortcut = match self {
            Self::Mute => "Ctrl+M",
            Self::Deafen => "Ctrl+Shift+D",
            _ => "",
        };
        Binding {
            shortcut: shortcut.into(),
            global: cfg!(windows)
                && matches!(
                    self,
                    Self::StopScreenShare | Self::ToggleCamera | Self::ToggleOverlay
                ),
        }
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Binding {
    pub shortcut: String,
    pub global: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Bindings {
    mute: Binding,
    deafen: Binding,
    microphone: Binding,
    push_to_talk: Binding,
    disconnect: Binding,
    stop_screen_share: Binding,
    toggle_camera: Binding,
    toggle_overlay: Binding,
}

impl Default for Bindings {
    fn default() -> Self {
        Self {
            mute: Action::Mute.binding(),
            deafen: Action::Deafen.binding(),
            microphone: Action::Microphone.binding(),
            push_to_talk: Action::PushToTalk.binding(),
            disconnect: Action::Disconnect.binding(),
            stop_screen_share: Action::StopScreenShare.binding(),
            toggle_camera: Action::ToggleCamera.binding(),
            toggle_overlay: Action::ToggleOverlay.binding(),
        }
    }
}

impl Bindings {
    pub fn get(&self, action: Action) -> &Binding {
        match action {
            Action::Mute => &self.mute,
            Action::Deafen => &self.deafen,
            Action::Microphone => &self.microphone,
            Action::PushToTalk => &self.push_to_talk,
            Action::Disconnect => &self.disconnect,
            Action::StopScreenShare => &self.stop_screen_share,
            Action::ToggleCamera => &self.toggle_camera,
            Action::ToggleOverlay => &self.toggle_overlay,
        }
    }

    pub fn set(&mut self, action: Action, binding: Binding) {
        *match action {
            Action::Mute => &mut self.mute,
            Action::Deafen => &mut self.deafen,
            Action::Microphone => &mut self.microphone,
            Action::PushToTalk => &mut self.push_to_talk,
            Action::Disconnect => &mut self.disconnect,
            Action::StopScreenShare => &mut self.stop_screen_share,
            Action::ToggleCamera => &mut self.toggle_camera,
            Action::ToggleOverlay => &mut self.toggle_overlay,
        } = binding;
    }

    pub fn find_shortcut(&self, chord: Chord) -> Option<Action> {
        Action::ALL
            .iter()
            .copied()
            .find(|&action| self.get(action).shortcut.parse() == Ok(chord))
    }
}

const FUNCTION_KEYS: [Named; 24] = [
    Named::F1,
    Named::F2,
    Named::F3,
    Named::F4,
    Named::F5,
    Named::F6,
    Named::F7,
    Named::F8,
    Named::F9,
    Named::F10,
    Named::F11,
    Named::F12,
    Named::F13,
    Named::F14,
    Named::F15,
    Named::F16,
    Named::F17,
    Named::F18,
    Named::F19,
    Named::F20,
    Named::F21,
    Named::F22,
    Named::F23,
    Named::F24,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ShortcutKey {
    Character(u8),
    Function(usize),
}

impl ShortcutKey {
    fn character(text: &str) -> Option<Self> {
        match text.as_bytes() {
            [byte] if byte.is_ascii_alphanumeric() => {
                Some(Self::Character(byte.to_ascii_uppercase()))
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Chord {
    key: ShortcutKey,
    modifiers: Modifiers,
}

impl Chord {
    pub fn from_key(key: &Key, modifiers: Modifiers) -> Option<Self> {
        let key = match key {
            Key::Character(text) => ShortcutKey::character(text)?,
            Key::Named(named) => {
                ShortcutKey::Function(FUNCTION_KEYS.iter().position(|key| key == named)? + 1)
            }
            _ => return None,
        };
        Self::new(key, modifiers)
    }

    fn new(key: ShortcutKey, modifiers: Modifiers) -> Option<Self> {
        let allowed = Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT;
        if !allowed.contains(modifiers)
            || (matches!(key, ShortcutKey::Character(_))
                && !modifiers.intersects(Modifiers::CTRL | Modifiers::ALT))
            || (key == ShortcutKey::Character(b'F') && modifiers.command())
        {
            return None;
        }
        Some(Self { key, modifiers })
    }
}

impl FromStr for Chord {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        const INVALID: &str =
            "Use a shortcut such as Ctrl+Shift+M or F9. Ctrl+F is reserved for search.";
        let mut parts = value.rsplit('+').map(str::trim);
        let name = parts.next().ok_or(INVALID)?;
        let key = ShortcutKey::character(name)
            .or_else(|| {
                let number = name.strip_prefix(['f', 'F'])?.parse::<usize>().ok()?;
                (1..=FUNCTION_KEYS.len())
                    .contains(&number)
                    .then_some(ShortcutKey::Function(number))
            })
            .ok_or(INVALID)?;
        let mut modifiers = Modifiers::empty();
        for part in parts {
            let modifier = match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => Modifiers::CTRL,
                "alt" => Modifiers::ALT,
                "shift" => Modifiers::SHIFT,
                _ => return Err(INVALID),
            };
            if modifiers.contains(modifier) {
                return Err(INVALID);
            }
            modifiers.insert(modifier);
        }
        Self::new(key, modifiers).ok_or(INVALID)
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (key, label) in [
            (Modifiers::CTRL, "Ctrl+"),
            (Modifiers::ALT, "Alt+"),
            (Modifiers::SHIFT, "Shift+"),
        ] {
            if self.modifiers.contains(key) {
                f.write_str(label)?;
            }
        }
        match self.key {
            ShortcutKey::Character(byte) => write!(f, "{}", char::from(byte)),
            ShortcutKey::Function(number) => write!(f, "F{number}"),
        }
    }
}
