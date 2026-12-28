#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod cache;
mod call;
mod conversation;
mod model;
mod platform;
mod remote;
mod server_config;
mod settings;
#[cfg(windows)]
mod updates;
mod vault;
mod video;
mod view;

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
    let application = iced::application(
        move || {
            App::boot(
                #[cfg(windows)]
                updates.clone(),
            )
        },
        App::update,
        view::view,
    );
    application
        .font(include_bytes!("../assets/lucide.ttf").as_slice())
        .title("Relay")
        .theme(view::theme)
        .subscription(|app| {
            iced::Subscription::batch([
                app.subscriptions(),
                iced::event::listen_with(|event, _, id| match event {
                    iced::Event::Window(window::Event::Unfocused) => {
                        Some(Message::CheckMinimized(id))
                    }
                    iced::Event::Window(window::Event::Focused) => Some(Message::Minimized(false)),
                    iced::Event::Keyboard(keyboard::Event::KeyPressed {
                        key: keyboard::Key::Character(key),
                        modifiers,
                        repeat: false,
                        ..
                    }) if modifiers.command() && key.eq_ignore_ascii_case("f") => {
                        Some(Message::Find)
                    }
                    iced::Event::Keyboard(keyboard::Event::KeyPressed {
                        key: keyboard::Key::Character(key),
                        modifiers,
                        repeat: false,
                        ..
                    }) if modifiers == keyboard::Modifiers::CTRL | keyboard::Modifiers::SHIFT => {
                        match key.as_ref() {
                            "m" | "M" => Some(Message::Mute),
                            "d" | "D" => Some(Message::Deafen),
                            _ => None,
                        }
                    }
                    iced::Event::Keyboard(keyboard::Event::KeyPressed {
                        key: keyboard::Key::Named(keyboard::key::Named::Escape),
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
                    _ => None,
                }),
            ])
        })
        .scale_factor(|app| f32::from(app.prefs.scale) / 100.0)
        .default_font(if cfg!(windows) {
            Font::with_name("Segoe UI")
        } else {
            Font::DEFAULT
        })
        .window(window::Settings {
            icon: window::icon::from_rgba(platform::icon_rgba(), 32, 32).ok(),
            size: Size::new(1160.0, 780.0),
            min_size: Some(Size::new(760.0, 540.0)),
            exit_on_close_request: false,
            ..window::Settings::default()
        })
        .run()
}
