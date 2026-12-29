use iced::{
    Task,
    widget::{Id, operation::focus},
};
use relay_client_sdk::control::{Error, Method, Role};
use relay_protocol::{
    control::{
        MAX_SLASH_ARGUMENT_BYTES, ManagedSlashCommand, SlashArgument, SlashCommand, SlashSettings,
        valid_slash_name,
    },
    v1::{Envelope, envelope::Payload},
};
use serde_json::Value;
use uuid::Uuid;

use super::{App, Message};
use crate::conversation;

pub type Managed = ManagedSlashCommand<Role>;

#[derive(Clone)]
pub enum Event {
    Open,
    Choose(String),
    ReloadCatalog,
    Catalog(u64, u64, Result<Vec<SlashCommand>, Error>),
    ReloadSettings,
    Settings(u64, u64, Result<Vec<Managed>, Error>),
    Edit(Option<String>),
    New,
    Name(String),
    Description(String),
    Response(String),
    MinimumRole(Role),
    Channel(Option<Uuid>),
    Enabled(bool),
    Save,
    ConfirmRemove(Option<String>),
    Remove(String),
    Saved(u64, u64, Result<(), Error>),
}

#[derive(Default)]
pub enum Load<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

pub struct Editor {
    pub name: String,
    pub editing: bool,
    pub built_in: bool,
    pub description: String,
    pub response: String,
    pub minimum_role: Role,
    pub channel: Option<Uuid>,
    pub enabled: bool,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            name: String::new(),
            editing: false,
            built_in: false,
            description: String::new(),
            response: String::new(),
            minimum_role: Role::Member,
            channel: None,
            enabled: true,
        }
    }
}

impl From<&Managed> for Editor {
    fn from(entry: &Managed) -> Self {
        Self {
            name: entry.name.clone(),
            editing: true,
            built_in: entry.built_in,
            description: entry.settings.description.clone(),
            response: entry.settings.response.clone().unwrap_or_default(),
            minimum_role: entry.settings.minimum_role,
            channel: entry.settings.channel_id,
            enabled: entry.settings.enabled,
        }
    }
}

impl Editor {
    pub fn valid(&self) -> bool {
        valid_slash_name(&self.name)
            && !self.description.trim().is_empty()
            && self.description.len() <= 160
            && (self.built_in || (!self.response.trim().is_empty() && self.response.len() <= 2048))
    }
}

struct InFlight {
    channel: Uuid,
    key: Uuid,
    request: Option<Uuid>,
    draft: String,
}

#[derive(Default)]
pub struct State {
    pub catalog: Load<Vec<SlashCommand>>,
    pub settings: Load<Vec<Managed>>,
    pub editor: Editor,
    pub creating: bool,
    pub busy: bool,
    pub confirming: Option<String>,
    catalog_revision: u64,
    settings_revision: u64,
    in_flight: Option<InFlight>,
}

impl State {
    pub(super) fn reset_catalog(&mut self) {
        self.catalog_revision += 1;
        self.catalog = Load::Idle;
    }

    pub(super) fn reset_management(&mut self) {
        self.settings_revision += 1;
        self.settings = Load::Idle;
        self.editor = Editor::default();
        self.creating = false;
        self.busy = false;
        self.confirming = None;
    }

    pub(super) fn catalog_idle(&self) -> bool {
        matches!(self.catalog, Load::Idle)
    }

    pub(super) fn settings_idle(&self) -> bool {
        matches!(self.settings, Load::Idle)
    }

    pub fn invoking(&self) -> bool {
        self.in_flight.is_some()
    }
}

pub fn input(draft: &str) -> Option<(&str, Option<&str>)> {
    let input = draft.strip_prefix('/')?;
    if input.starts_with('/') {
        return None;
    }
    Some(match input.split_once(char::is_whitespace) {
        Some((name, argument)) => (name, Some(argument.trim())),
        None => (input, None),
    })
}

impl App {
    pub(super) fn load_slash_catalog(&mut self) -> Task<Message> {
        if !self.online() || matches!(self.slash.catalog, Load::Loading) {
            return Task::none();
        }
        let Some((account, channel)) = self.account.as_ref().zip(self.current_channel()) else {
            return Task::none();
        };
        let path = format!(
            "communities/{}/channels/{}/commands",
            channel.community_id, channel.id
        );
        let (api, token) = (account.api.clone(), account.secret.clone());
        self.slash.catalog = Load::Loading;
        self.slash.catalog_revision += 1;
        let (generation, revision) = (self.generation, self.slash.catalog_revision);
        Task::perform(
            async move { api.send(Method::GET, &path, Some(&token), None).await },
            move |result| Message::Slash(Event::Catalog(generation, revision, result)),
        )
    }

    pub(super) fn load_slash_settings(&mut self) -> Task<Message> {
        if !self.online()
            || self.slash.busy
            || matches!(self.slash.settings, Load::Loading)
            || self.community_role().is_none_or(|role| role < Role::Admin)
        {
            return Task::none();
        }
        let Some((account, community)) = self.account.as_ref().zip(self.community) else {
            return Task::none();
        };
        let (api, token) = (account.api.clone(), account.secret.clone());
        self.slash.settings = Load::Loading;
        self.slash.settings_revision += 1;
        let (generation, revision) = (self.generation, self.slash.settings_revision);
        Task::perform(
            async move {
                api.send(
                    Method::GET,
                    &format!("communities/{community}/commands"),
                    Some(&token),
                    None,
                )
                .await
            },
            move |result| Message::Slash(Event::Settings(generation, revision, result)),
        )
    }

    pub(super) fn slash_event(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::Open => {
                if self.chat.compose.is_empty() {
                    self.chat.compose.push('/');
                }
                return Task::batch([focus(Id::new("composer")), self.load_slash_catalog()]);
            }
            Event::Choose(name) => {
                if matches!(&self.slash.catalog, Load::Ready(entries) if entries.iter().any(|entry| entry.name == name))
                {
                    self.chat.compose = format!("/{name} ");
                    return focus(Id::new("composer"));
                }
            }
            Event::ReloadCatalog => return self.load_slash_catalog(),
            Event::ReloadSettings => return self.load_slash_settings(),
            Event::Catalog(generation, revision, result)
                if generation == self.generation && revision == self.slash.catalog_revision =>
            {
                if result.as_ref().is_err_and(|error| error.unauthorized()) {
                    return self.expired();
                }
                self.slash.catalog = match result {
                    Ok(entries) => Load::Ready(entries),
                    Err(Error::Rejected { status: 404, .. }) => {
                        Load::Failed("Commands are unavailable in this channel.".into())
                    }
                    Err(error) => Load::Failed(super::describe(error)),
                };
            }
            Event::Settings(generation, revision, result)
                if generation == self.generation && revision == self.slash.settings_revision =>
            {
                if result.as_ref().is_err_and(|error| error.unauthorized()) {
                    return self.expired();
                }
                self.slash.settings = match result {
                    Ok(entries) => Load::Ready(entries),
                    Err(error) => Load::Failed(super::describe(error)),
                };
            }
            Event::Saved(generation, revision, result)
                if generation == self.generation && revision == self.slash.settings_revision =>
            {
                self.slash.busy = false;
                match result {
                    Ok(()) => {
                        self.slash.editor = Editor::default();
                        self.slash.creating = false;
                        self.slash.confirming = None;
                        self.slash.reset_catalog();
                        return if self.pane == super::Pane::Chat
                            && input(&self.chat.compose).is_some()
                        {
                            self.slash.settings = Load::Idle;
                            self.load_slash_catalog()
                        } else {
                            self.load_slash_settings()
                        };
                    }
                    Err(error) if error.unauthorized() => return self.expired(),
                    Err(error) => self.error = Some(settings_error(error)),
                }
            }
            Event::New if !self.slash.busy => {
                self.slash.confirming = None;
                self.slash.creating = true;
                self.slash.editor = Editor::default();
                return Task::batch([super::settings_top(), focus(Id::new("command-name"))]);
            }
            Event::Edit(name) if !self.slash.busy => {
                self.slash.creating = false;
                self.slash.confirming = None;
                self.slash.editor = match (&self.slash.settings, name) {
                    (Load::Ready(entries), Some(name)) => entries
                        .iter()
                        .find(|entry| entry.name == name)
                        .map(Editor::from)
                        .unwrap_or_default(),
                    _ => Editor::default(),
                };
                return super::settings_top();
            }
            Event::Name(name) if !self.slash.busy && !self.slash.editor.editing => {
                self.slash.editor.name = name
            }
            Event::Description(value) if !self.slash.busy => self.slash.editor.description = value,
            Event::Response(value) if !self.slash.busy => self.slash.editor.response = value,
            Event::MinimumRole(value) if !self.slash.busy => self.slash.editor.minimum_role = value,
            Event::Channel(value) if !self.slash.busy => self.slash.editor.channel = value,
            Event::Enabled(value) if !self.slash.busy => self.slash.editor.enabled = value,
            Event::ConfirmRemove(name) if !self.slash.busy => self.slash.confirming = name,
            Event::Save if self.slash.editor.valid() => {
                let editor = &self.slash.editor;
                let settings = SlashSettings {
                    description: editor.description.clone(),
                    response: (!editor.built_in).then(|| editor.response.clone()),
                    minimum_role: editor.minimum_role,
                    channel_id: editor.channel,
                    enabled: editor.enabled,
                };
                let method = if editor.editing {
                    Method::PUT
                } else {
                    Method::POST
                };
                let name = editor.name.clone();
                let Ok(body) = serde_json::to_value(settings) else {
                    return Task::none();
                };
                return self.write_slash_settings(method, &name, Some(body));
            }
            Event::Remove(name) if self.slash.confirming.as_ref() == Some(&name) => {
                return self.write_slash_settings(Method::DELETE, &name, None);
            }
            _ => {}
        }
        Task::none()
    }

    fn write_slash_settings(
        &mut self,
        method: Method,
        name: &str,
        body: Option<Value>,
    ) -> Task<Message> {
        if !self.online()
            || self.slash.busy
            || !matches!(self.slash.settings, Load::Ready(_))
            || !valid_slash_name(name)
            || self.community_role().is_none_or(|role| role < Role::Admin)
        {
            return Task::none();
        }
        let Some((account, community)) = self.account.as_ref().zip(self.community) else {
            return Task::none();
        };
        self.slash.busy = true;
        self.error = None;
        self.slash.settings_revision += 1;
        let (generation, revision) = (self.generation, self.slash.settings_revision);
        let (api, token) = (account.api.clone(), account.secret.clone());
        let path = format!("communities/{community}/commands/{name}");
        Task::perform(
            async move {
                api.send::<Value>(method, &path, Some(&token), body)
                    .await
                    .map(|_| ())
            },
            move |result| Message::Slash(Event::Saved(generation, revision, result)),
        )
    }

    pub(super) fn invoke_slash(&mut self, channel: Uuid) -> Task<Message> {
        if !self.online() || self.slash.invoking() {
            return Task::none();
        }
        let Some((name, argument)) = input(&self.chat.compose) else {
            return Task::none();
        };
        let name = name.to_ascii_lowercase();
        let Load::Ready(entries) = &self.slash.catalog else {
            return self.load_slash_catalog();
        };
        let Some(command) = entries.iter().find(|entry| entry.name == name) else {
            if argument.is_none() && !name.is_empty() {
                let mut matches = entries.iter().filter(|entry| entry.name.starts_with(&name));
                if let (Some(entry), None) = (matches.next(), matches.next()) {
                    return self.slash_event(Event::Choose(entry.name.clone()));
                }
            }
            return Task::none();
        };
        let argument = argument.unwrap_or_default();
        if command.argument == SlashArgument::Text && argument.is_empty() {
            self.chat.compose = format!("/{name} ");
            return focus(Id::new("composer"));
        }
        if argument.len() > MAX_SLASH_ARGUMENT_BYTES {
            self.error = Some("Command input must fit within 1024 bytes.".into());
            return Task::none();
        }
        let key = Uuid::new_v4();
        if self.chat_send(conversation::Command::InvokeSlash {
            channel,
            key,
            name,
            argument: argument.into(),
        }) {
            self.error = None;
            self.slash.in_flight = Some(InFlight {
                channel,
                key,
                request: None,
                draft: self.chat.compose.clone(),
            });
        } else {
            self.error = Some("Chat is busy. Try running the command again.".into());
        }
        Task::none()
    }

    pub(super) fn slash_submitted(&mut self, key: Uuid, request: Option<Uuid>) {
        if let Some(in_flight) = &mut self.slash.in_flight
            && in_flight.key == key
        {
            if let Some(request) = request {
                in_flight.request = Some(request);
            } else {
                self.slash.in_flight = None;
                self.error = Some("Chat is busy. Try running the command again.".into());
            }
        }
    }

    pub(super) fn slash_connection_ended(&mut self) {
        if self.slash.in_flight.take().is_some() {
            self.error =
                Some("Command delivery could not be confirmed. Check the channel history.".into());
        }
    }

    pub(super) fn slash_reply(&mut self, event: &Envelope) -> Option<Task<Message>> {
        let pending = self.slash.in_flight.as_ref()?;
        match &event.payload {
            Some(Payload::TextAccepted(ack))
                if ack.client_message_id.parse::<Uuid>() == Ok(pending.key) =>
            {
                if self.channel == Some(pending.channel) {
                    if self.chat.compose == pending.draft {
                        self.chat.compose.clear();
                    }
                } else if self.chat.drafts.get(&pending.channel) == Some(&pending.draft) {
                    self.chat.drafts.remove(&pending.channel);
                }
                self.slash.in_flight = None;
                None
            }
            Some(Payload::RealtimeError(error))
                if !error.fatal
                    && event
                        .message_id
                        .parse::<Uuid>()
                        .ok()
                        .is_some_and(|id| Some(id) == pending.request) =>
            {
                self.slash.in_flight = None;
                self.error = Some(invocation_error(&error.code).into());
                Some(
                    if error.code == "command_unavailable" || error.code == "not_found" {
                        self.load_slash_catalog()
                    } else {
                        Task::none()
                    },
                )
            }
            _ => None,
        }
    }
}

fn invocation_error(code: &str) -> &'static str {
    match code {
        "command_unavailable" | "not_found" => "That command is no longer available here.",
        "invalid_command_argument" => "Check the command’s input and try again.",
        "invalid_command_sides" => "Enter a number of sides from 2 to 1000.",
        "command_result_too_large" => "The result is too long. Try shorter input.",
        "unsupported_command" => "This server does not support slash commands.",
        _ => "The server could not run this command.",
    }
}

fn settings_error(error: Error) -> String {
    if let Error::Rejected { code, .. } = &error {
        match code.as_str() {
            "already_exists" => return "A command already uses that name.".into(),
            "command_limit_reached" => {
                return "This community already has 32 custom commands.".into();
            }
            "invalid_command_description" => {
                return "Enter a description of up to 160 bytes on one line.".into();
            }
            "invalid_command_response" => return "Enter a response of up to 2048 bytes.".into(),
            _ => {}
        }
    }
    super::describe(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_slash_commands_from_escaped_messages() {
        assert_eq!(input("/"), Some(("", None)));
        assert_eq!(
            input("/welcome   Relay team"),
            Some(("welcome", Some("Relay team")))
        );
        assert_eq!(input("/roll "), Some(("roll", Some(""))));
        assert_eq!(input("//roll"), None);
        assert_eq!(input("Talk about /roll"), None);
    }
}
