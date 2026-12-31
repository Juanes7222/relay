#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod cache;
mod call;
mod conversation;
mod model;
mod overlay;
mod platform;
mod remote;
mod server_config;
mod settings;
#[cfg(windows)]
mod updates;
mod vault;
mod video;
mod view;
mod voice_shortcuts;

use iced::{Font, Size, keyboard, window};
use model::{App, Message};

fn main() -> iced::Result {
    #[cfg(windows)]
    {
        if updates::run_helper() {
            return Ok(());
        }
        match updates::Session::open() {
            Ok(Some(updates)) => {
                let result = run(Some(updates.clone()));
                if result.is_ok() {
                    updates.apply_on_exit();
                }
                result
            }
            Ok(None) => run(None),
            Err(error) => {
                eprintln!("Relay startup: {error:#}");
                Ok(())
            }
        }
    }
    #[cfg(not(windows))]
    run()
}

fn run(#[cfg(windows)] updates: Option<updates::Session>) -> iced::Result {
    let application = iced::daemon(
        move || {
            let (mut app, boot) = App::boot(
                #[cfg(windows)]
                updates.clone(),
            );
            let (id, open) = window::open(window::Settings {
                icon: window::icon::from_rgba(platform::icon_rgba(), 32, 32).ok(),
                size: Size::new(1160.0, 780.0),
                min_size: Some(Size::new(760.0, 540.0)),
                exit_on_close_request: false,
                ..window::Settings::default()
            });
            app.windows.main = id;
            (app, iced::Task::batch([open.discard(), boot]))
        },
        App::update,
        view::window_view,
    );
    application
        .font(include_bytes!("../assets/lucide.ttf").as_slice())
        .title(|app: &App, id| {
            if app.windows.main == id {
                "Relay".to_owned()
            } else {
                "Relay · Picture in picture".to_owned()
            }
        })
        .theme(|app: &App, id| {
            if app.windows.main == id {
                view::theme(app)
            } else {
                view::palette_theme(true)
            }
        })
        .subscription(|app| {
            iced::Subscription::batch([
                app.subscriptions(),
                iced::event::listen_with(|event, _, id| {
                    let msg = match event {
                        iced::Event::Window(window::Event::Unfocused) => {
                            Some(Message::CheckMinimized(id))
                        }
                        iced::Event::Window(window::Event::Focused) => {
                            Some(Message::WindowFocused(id))
                        }
                        iced::Event::Keyboard(keyboard::Event::KeyPressed {
                            key: keyboard::Key::Character(key),
                            modifiers,
                            repeat: false,
                            ..
                        }) if modifiers == keyboard::Modifiers::CTRL
                            && key.eq_ignore_ascii_case("f") =>
                        {
                            Some(Message::Find)
                        }
                        iced::Event::Keyboard(keyboard::Event::KeyPressed {
                            key: keyboard::Key::Named(keyboard::key::Named::Escape),
                            repeat: false,
                            ..
                        }) => Some(Message::Dismiss),
                        iced::Event::Keyboard(keyboard::Event::KeyPressed {
                            key: keyboard::Key::Named(keyboard::key::Named::Tab),
                            modifiers,
                            ..
                        }) => Some(if modifiers.shift() {
                            Message::FocusPrevious
                        } else {
                            Message::FocusNext
                        }),
                        iced::Event::Keyboard(keyboard::Event::KeyPressed {
                            key,
                            physical_key,
                            modifiers,
                            repeat: false,
                            ..
                        }) => {
                            use keyboard::key::Named;
                            if matches!(
                                key,
                                keyboard::Key::Named(
                                    Named::Control
                                        | Named::Shift
                                        | Named::Alt
                                        | Named::AltGraph
                                        | Named::Super
                                )
                            ) {
                                None
                            } else {
                                Some(
                                    voice_shortcuts::Chord::from_key(&key, physical_key, modifiers)
                                        .map_or(
                                            Message::UnsupportedShortcutKey,
                                            Message::VoiceShortcut,
                                        ),
                                )
                            }
                        }
                        iced::Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                            Some(Message::ShortcutModifiers(modifiers))
                        }
                        _ => None,
                    }?;
                    Some((id, msg))
                })
                .with((app.windows.main, app.voice_shortcut_editor.recording))
                .filter_map(|((main, recording), (id, msg))| {
                    (id == main && (recording || !matches!(msg, Message::UnsupportedShortcutKey)))
                        .then_some(msg)
                }),
            ])
        })
        .scale_factor(|app, id| {
            if app.windows.main == id {
                f32::from(app.prefs.scale) / 100.0
            } else {
                1.0
            }
        })
        .default_font(if cfg!(windows) {
            Font::with_name("Segoe UI")
        } else {
            Font::DEFAULT
        })
        .run()
}
