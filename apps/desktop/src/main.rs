mod settings;

use iced::{
    Element, Task, Theme,
    widget::{checkbox, column, text},
};

use settings::SettingsStore;

fn main() -> iced::Result {
    iced::application(Desktop::boot, Desktop::update, Desktop::view)
        .title("Relay")
        .theme(Desktop::theme)
        .window_size((440.0, 240.0))
        .run()
}

enum Desktop {
    Loading,
    Ready {
        store: SettingsStore,
        dark_mode: bool,
        saving: bool,
        error: Option<String>,
    },
    Failed(String),
}

#[derive(Debug, Clone)]
enum Message {
    SettingsLoaded(Result<(SettingsStore, bool), String>),
    DarkModeRequested(bool),
    DarkModeSaved(Result<bool, String>),
}

impl Desktop {
    fn boot() -> (Self, Task<Message>) {
        let load = async {
            let store = SettingsStore::open().await?;
            let dark_mode = store.dark_mode().await?;
            Ok::<_, anyhow::Error>((store, dark_mode))
        };
        (
            Self::Loading,
            Task::perform(load, |result| {
                Message::SettingsLoaded(result.map_err(|error| format!("{error:#}")))
            }),
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match (self, message) {
            (state @ Self::Loading, Message::SettingsLoaded(result)) => {
                *state = match result {
                    Ok((store, dark_mode)) => Self::Ready {
                        store,
                        dark_mode,
                        saving: false,
                        error: None,
                    },
                    Err(error) => Self::Failed(error),
                };
            }
            (
                Self::Ready {
                    store,
                    saving,
                    error,
                    ..
                },
                Message::DarkModeRequested(enabled),
            ) if !*saving => {
                *saving = true;
                *error = None;
                let store = store.clone();
                return Task::perform(
                    async move { store.save_dark_mode(enabled).await },
                    move |result| {
                        Message::DarkModeSaved(
                            result
                                .map(|()| enabled)
                                .map_err(|error| format!("{error:#}")),
                        )
                    },
                );
            }
            (
                Self::Ready {
                    dark_mode,
                    saving,
                    error,
                    ..
                },
                Message::DarkModeSaved(result),
            ) => {
                *saving = false;
                match result {
                    Ok(enabled) => *dark_mode = enabled,
                    Err(message) => *error = Some(message),
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn theme(&self) -> Theme {
        match self {
            Self::Ready {
                dark_mode: true, ..
            } => Theme::Dark,
            _ => Theme::Light,
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let content = match self {
            Self::Loading => column![text("Opening local settings…")],
            Self::Failed(error) => column![text("Local settings are unavailable."), text(error)],
            Self::Ready {
                dark_mode,
                saving,
                error,
                ..
            } => {
                let toggle = checkbox(*dark_mode)
                    .label("Dark mode")
                    .on_toggle_maybe((!*saving).then_some(Message::DarkModeRequested));
                let mut content = column![text("Appearance").size(24), toggle].spacing(12);
                if let Some(error) = error {
                    content = content.push(text(error));
                }
                content
            }
        };
        content.padding(24).into()
    }
}
