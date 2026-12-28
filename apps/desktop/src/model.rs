use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use futures_util::stream;
use iced::{Task, window};
use relay_client_sdk::control::Method;
use relay_client_sdk::{
    Status,
    control::{Channel, Control, Error, Invitation, Kind, Member, Role, Sessions, User},
};
use relay_media_server::{
    ProcessingOptions,
    client::NetworkStats,
    devices::{self, AudioControls, AudioSettings, AudioState, DeviceSelection},
};
use relay_protocol::v1::{MAX_TEXT_BYTES, envelope::Payload};
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;

pub(crate) mod discovery;
pub(crate) mod federation;

use crate::{
    cache::{Catalog, Line, Pending, Profile, Scope, Timeline},
    call, conversation, platform, remote,
    server_config::ServerConfig,
    settings::{Preferences, SettingsStore},
    vault,
};

const MAX_VISIBLE: usize = 160;
const CHAT_SCROLL: &str = "relay.conversation";

#[derive(Clone)]
pub enum Message {
    Video(crate::video::Action),
    VideoSources(u64, Result<Vec<crate::video::Source>, String>),
    Boot(Result<Box<Boot>, String>),
    AuthField(Field, String),
    ToggleRegister,
    ToggleVoiceServer,
    Remember(bool),
    Authenticate,
    Authenticated(Result<Box<Login>, String>),
    Federated(federation::Event),
    Discovery(discovery::Event),
    Verified(u64, Result<User, Error>),
    Catalog(u64, Result<Catalog, Error>),
    LocalLine(u64, Uuid, Result<Timeline, String>),
    LoadedPending(u64, Result<Vec<Pending>, String>),
    Community(Uuid),
    ToggleCommunities,
    MenuAnchor(iced::Point, iced::Size),
    ShowMenu(MenuTarget),
    MenuFrame(Instant),
    CloseMenu,
    MenuAction(Box<Message>),
    FindAuthor(String),
    TogglePeople,
    ToggleSearch,
    Find,
    Latest,
    Search(String),
    Dismiss,
    Diagnostics,
    Confirm,
    CheckMinimized(window::Id),
    Minimized(bool),
    Channel(Uuid),
    Pane(Pane),
    Chat(u64, conversation::Event),
    ChatStopped(u64),
    Compose(String),
    Send,
    Queued(u64, Pending, Result<(), String>),
    AckRecorded(u64, Uuid, Result<(), String>),
    PendingAction(Uuid, bool),
    Older,
    Scrolled(bool),
    Call(u64, call::Event),
    CallStopped(u64),
    Join(Uuid),
    Leave,
    Mic,
    Mute,
    Deafen,
    Gain(String, f32),
    Pref(Pref),
    Devices(Result<Vec<devices::AudioDevice>, String>),
    RefreshDevices,
    Remote(remote::Change),
    RemoteDone(u64, Result<remote::ViewData, Error>),
    AdminField(AdminField, String),
    ChannelKind(Kind),
    ChannelRole(Role),
    EditChannel(Uuid),
    CancelEdit,
    SubmitChannel,
    Copy(String),
    LocalResult(u64, Result<(), String>),
    PrefSaved(Result<(), String>),
    Logout,
    LoggedOut(Result<(), String>),
    Tick,
    WindowClosed(window::Id),
    WindowResized(f32),
    FocusNext,
    FocusPrevious,
    Platform(platform::Action),
    #[cfg(windows)]
    UpdateStatus(crate::updates::Status),
    Quit,
    Exit,
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Desktop event")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Chat,
    Voice,
    Manage,
    Channels,
    Members,
    Preferences,
    Appearance,
    Sessions,
    Discover,
}

#[derive(Clone, Copy)]
pub enum Field {
    Origin,
    Voice,
    Username,
    Password,
    Invite,
}

#[derive(Clone)]
pub enum Pref {
    Dark(bool),
    ReduceMotion(bool),
    Scale(u16),
    Tray(bool),
    Notifications(bool),
    PushToTalk(bool),
    Shortcut,
    Input(String),
    Output(String),
    Noise(bool),
    Echo(bool),
}

#[derive(Clone, Copy)]
pub enum AdminField {
    Community,
    Rename,
    Invite,
    Channel,
    Shortcut,
}

#[derive(Clone)]
pub struct Boot {
    store: SettingsStore,
    preferences: Preferences,
    server: ServerConfig,
    restored: Option<(Login, Catalog)>,
}

#[derive(Clone)]
pub struct Login {
    profile: Profile,
    secret: String,
    remember: bool,
}

pub struct Form {
    pub origin: String,
    pub voice: String,
    pub managed_server: bool,
    pub username: String,
    pub password: String,
    pub invite: String,
    pub register: bool,
    pub show_voice: bool,
    pub remember: bool,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            origin: "http://127.0.0.1:8080".into(),
            voice: String::new(),
            managed_server: false,
            username: String::new(),
            password: String::new(),
            invite: String::new(),
            register: false,
            show_voice: false,
            remember: vault::AVAILABLE,
        }
    }
}

pub struct Account {
    pub profile: Profile,
    secret: String,
    api: Control,
    writes: Arc<Mutex<bool>>,
    pub catalog: Catalog,
    pub verified: bool,
    refreshing: bool,
    catalog_ready: bool,
    checking: bool,
    socket: Option<mpsc::Sender<conversation::Command>>,
    pub status: Status,
}

pub struct Draft {
    pub community: String,
    pub rename: String,
    pub invitation: String,
    pub channel: String,
    pub editing: Option<Uuid>,
    pub kind: Kind,
    pub minimum: Role,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            community: String::new(),
            rename: String::new(),
            invitation: String::new(),
            channel: String::new(),
            editing: None,
            kind: Kind::Text,
            minimum: Role::Member,
        }
    }
}

#[derive(Default)]
pub struct Chat {
    pub lines: BTreeMap<u64, Line>,
    pub pending: Vec<Pending>,
    requests: HashMap<String, Uuid>,
    queued: HashSet<Uuid>,
    pub online: HashSet<String>,
    pub before: Option<u64>,
    loaded_history: bool,
    pub loading: bool,
    pub follows_live: bool,
    pub compose: String,
    drafts: HashMap<Uuid, String>,
    saving: bool,
}

pub struct ActiveCall {
    pub handle: call::Call,
    pub status: &'static str,
    pub microphone: bool,
    pub muted: bool,
    pub deafened: bool,
    pub audio: AudioState,
    pub network: NetworkStats,
    pub gains: HashMap<String, f32>,
    pub roster: Vec<String>,
    pub video: crate::video::ViewState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MenuTarget {
    Channel(Uuid),
    Message(u64),
    Member(Uuid),
    Audio,
}

#[derive(Default)]
pub struct ContextMenu {
    pub anchor: iced::Point,
    pub bounds: iced::Size,
    pub target: Option<MenuTarget>,
    opened: Option<Instant>,
    pub offset: f32,
}

impl ContextMenu {
    fn show(&mut self, target: MenuTarget, reduce_motion: bool) {
        self.target = Some(target);
        self.opened = (!reduce_motion).then(Instant::now);
        self.offset = if reduce_motion { 0. } else { 6. };
    }

    fn animate(&mut self, now: Instant) {
        if let Some(start) = self.opened {
            let t = (now.saturating_duration_since(start).as_secs_f32() / 0.14).min(1.);
            self.offset = 6. * (1. - t).powi(3);
            if t >= 1. {
                self.opened = None;
            }
        }
    }
}

pub struct App {
    pub menu: ContextMenu,
    store: Option<SettingsStore>,
    pub initializing: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub form: Form,
    pub federation: federation::Federation,
    pub discovery: discovery::Discovery,
    pub prefs: Preferences,
    pub account: Option<Account>,
    pub community: Option<Uuid>,
    pub channel: Option<Uuid>,
    pub pane: Pane,
    pub chat: Chat,
    pub call: Option<ActiveCall>,
    pub members: Vec<Member>,
    pub invitations: Vec<Invitation>,
    pub issued: Option<String>,
    pub sessions: Option<Sessions>,
    pub draft: Draft,
    pub devices: Vec<devices::AudioDevice>,
    pub shortcut: String,
    pub width: f32,
    pub show_communities: bool,
    pub people: Option<bool>,
    pub search: Option<String>,
    pub diagnostics: bool,
    pub confirmation: Option<remote::Change>,
    pub offset: time::UtcOffset,
    pub hidden: bool,
    minimized: bool,
    pub platform: Option<platform::Platform>,
    generation: u64,
    call_id: u64,
    notified: Option<Instant>,
    remote_busy: bool,
    prefs_dirty: bool,
    prefs_saving: bool,
    next_sync: Instant,
    quitting: bool,
    #[cfg(windows)]
    updates: Option<crate::updates::Session>,
    #[cfg(windows)]
    pub update_status: crate::updates::Status,
}

impl App {
    pub fn boot(#[cfg(windows)] updates: Option<crate::updates::Session>) -> (Self, Task<Message>) {
        let (actions, receive) = mpsc::channel(8);
        let action_stream = stream::unfold(receive, |mut receive| async {
            receive.recv().await.map(|action| (action, receive))
        });
        let app = Self::new(Some(platform::Platform::new(actions)));
        let boot = Task::batch([
            Task::run(action_stream, Message::Platform),
            Task::perform(load(), Message::Boot),
        ]);
        #[cfg(windows)]
        let (app, boot) = {
            let mut app = app;
            let worker = updates.as_ref().map_or_else(Task::none, |session| {
                app.update_status = crate::updates::Status::Checking;
                Task::run(session.statuses(), Message::UpdateStatus)
            });
            app.updates = updates;
            (app, Task::batch([boot, worker]))
        };
        (app, boot)
    }

    fn new(platform: Option<platform::Platform>) -> Self {
        Self {
            menu: ContextMenu::default(),
            store: None,
            initializing: true,
            busy: false,
            error: None,
            form: Form::default(),
            federation: federation::Federation::default(),
            discovery: discovery::Discovery::default(),
            prefs: Preferences::default(),
            account: None,
            community: None,
            channel: None,
            pane: Pane::Chat,
            chat: Chat::default(),
            call: None,
            members: Vec::new(),
            invitations: Vec::new(),
            issued: None,
            sessions: None,
            draft: Draft::default(),
            devices: Vec::new(),
            shortcut: "F8".into(),
            width: 1160.0,
            show_communities: false,
            people: None,
            search: None,
            diagnostics: false,
            confirmation: None,
            offset: time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC),
            hidden: false,
            minimized: false,
            platform,
            generation: 0,
            call_id: 0,
            notified: None,
            remote_busy: false,
            prefs_dirty: false,
            prefs_saving: false,
            next_sync: Instant::now(),
            quitting: false,
            #[cfg(windows)]
            updates: None,
            #[cfg(windows)]
            update_status: crate::updates::Status::Disabled,
        }
    }

    pub fn subscriptions(&self) -> iced::Subscription<Message> {
        iced::Subscription::batch([
            iced::time::every(Duration::from_secs(2)).map(|_| Message::Tick),
            window::close_requests().map(Message::WindowClosed),
            window::resize_events().map(|(_, size)| Message::WindowResized(size.width)),
        ])
    }

    pub fn online(&self) -> bool {
        self.account
            .as_ref()
            .is_some_and(|a| a.verified && a.catalog_ready && a.status == Status::Ready)
    }

    pub fn community_role(&self) -> Option<Role> {
        self.account
            .as_ref()?
            .catalog
            .communities
            .iter()
            .find(|community| Some(community.id) == self.community)
            .map(|community| community.role)
    }

    pub fn current_channel(&self) -> Option<&Channel> {
        self.account.as_ref()?.catalog.channel(self.channel?)
    }

    pub fn update(&mut self, msg: Message) -> Task<Message> {
        let task = self.update_inner(msg);
        #[cfg(windows)]
        if let Some(updates) = &self.updates {
            updates.set_call_active(self.call.is_some() || self.quitting);
        }
        if let Some(call) = &mut self.call {
            let visible = self.pane == Pane::Voice && !self.hidden && !self.minimized;
            if call.video.request.visible != visible {
                call.video.request.visible = visible;
                if !visible {
                    call.video.frames.clear();
                    for kind in relay_media_server::video::SourceKind::ALL {
                        let index = kind as usize;
                        if call.video.request.capture[index]
                            .as_ref()
                            .is_some_and(|s| !s.live)
                        {
                            call.video.act(crate::video::Action::Stop(kind));
                        }
                    }
                }
                call.handle.video.send_replace(call.video.request.clone());
            }
        }
        task
    }

    fn update_inner(&mut self, msg: Message) -> Task<Message> {
        if matches!(
            &msg,
            Message::WindowResized(_)
                | Message::WindowClosed(_)
                | Message::CheckMinimized(_)
                | Message::Find
        ) {
            self.menu.target = None;
        }
        match msg {
            Message::Video(action) => {
                if let Some(call) = &mut self.call {
                    if matches!(action, crate::video::Action::FindSources) {
                        let id = call.handle.id;
                        call.video.act(action);
                        return Task::perform(
                            async {
                                tokio::task::spawn_blocking(crate::video::sources)
                                    .await
                                    .unwrap_or_else(|_| {
                                        Err("Capture sources could not be listed.".into())
                                    })
                            },
                            move |result| Message::VideoSources(id, result),
                        );
                    }
                    let audio_id = match action {
                        crate::video::Action::MuteShared(id) => Some(id),
                        _ => None,
                    };
                    call.video.act(action);
                    if let Some(id) = audio_id {
                        let key = format!("{}{id}", relay_media_server::video::SHARE_AUDIO_PREFIX);
                        call.handle.controls.set_gain(
                            &key,
                            if call.video.muted_audio.contains(&id) {
                                0.
                            } else {
                                1.
                            },
                        );
                    }
                    call.handle.video.send_replace(call.video.request.clone());
                }
            }
            Message::VideoSources(id, result) => {
                if let Some(call) = self.call.as_mut().filter(|call| call.handle.id == id) {
                    call.video.act(crate::video::Action::Sources(result));
                }
            }
            Message::MenuAnchor(point, bounds) => {
                self.menu.anchor = point;
                self.menu.bounds = bounds;
            }
            Message::ShowMenu(target) => self.menu.show(target, self.prefs.reduce_motion),
            Message::MenuFrame(at) => self.menu.animate(at),
            Message::CloseMenu => self.menu.target = None,
            Message::Dismiss if self.menu.target.is_some() => self.menu.target = None,
            Message::MenuAction(action) => {
                self.menu.target = None;
                return self.update(*action);
            }
            Message::FindAuthor(author) => {
                self.search = Some(format!("from:{author}"));
                return self.update(Message::Find);
            }
            Message::Boot(result) => {
                self.initializing = false;
                match result {
                    Ok(boot) => {
                        self.store = Some(boot.store);
                        self.shortcut.clone_from(&boot.preferences.shortcut);
                        self.prefs = boot.preferences;
                        self.configure_shortcut();
                        match boot.server {
                            ServerConfig::Manual => {}
                            ServerConfig::Configured(origin) => {
                                self.form.managed_server = true;
                                self.form.origin = origin;
                            }
                            ServerConfig::Invalid(error) => {
                                self.form.managed_server = true;
                                self.form.origin.clear();
                                self.error = Some(error);
                                return Task::none();
                            }
                        }
                        if let Some((login, catalog)) = boot.restored {
                            return self.activate(login, catalog);
                        }
                        return self.discover_identity_providers();
                    }
                    Err(error) => self.error = Some(error),
                }
            }
            Message::AuthField(field, value) => {
                if self.busy
                    || (self.form.managed_server && matches!(field, Field::Origin | Field::Voice))
                {
                    return Task::none();
                }
                if matches!(field, Field::Origin) && self.form.origin != value {
                    self.federation.directory = None;
                    self.federation.loading_directory = false;
                }
                let target = match field {
                    Field::Origin => &mut self.form.origin,
                    Field::Voice => &mut self.form.voice,
                    Field::Username => &mut self.form.username,
                    Field::Password => &mut self.form.password,
                    Field::Invite => &mut self.form.invite,
                };
                if value.len() <= 1024 {
                    *target = value;
                }
            }
            Message::ToggleRegister => {
                if self.busy {
                    return Task::none();
                }
                self.form.register = !self.form.register;
                self.error = None;
            }
            Message::ToggleVoiceServer if !self.form.managed_server => {
                self.form.show_voice = !self.form.show_voice;
            }
            Message::Remember(value) => self.form.remember = value,
            Message::Authenticate => return self.authenticate(),
            Message::Federated(event) => return self.federated(event),
            Message::Discovery(event) => return self.discover(event),
            Message::Authenticated(result) => {
                self.busy = false;
                match result {
                    Ok(login) => {
                        self.form.invite.clear();
                        return self.activate(*login, Catalog::default());
                    }
                    Err(error) => self.error = Some(error),
                }
            }
            Message::Verified(generation, result) if generation == self.generation => {
                if let Some(account) = &mut self.account {
                    account.checking = false;
                    match result {
                        Ok(user) if user.id == account.profile.user.id => {
                            account.verified = true;
                            account.profile.user = user;
                            return self.refresh_catalog();
                        }
                        Ok(_) | Err(Error::Rejected { status: 401, .. }) => return self.expired(),
                        Err(error) => self.error = Some(describe(error)),
                    }
                }
            }
            Message::Catalog(generation, result) if generation == self.generation => {
                return self.update_catalog(result);
            }
            Message::CheckMinimized(id) => {
                return window::is_minimized(id)
                    .map(|value| Message::Minimized(value.unwrap_or(false)));
            }
            Message::Minimized(value) => {
                self.minimized = value;
                if let Some(call) = &self.call {
                    call.handle.set_visible(!value && !self.hidden);
                }
            }
            Message::Diagnostics => self.diagnostics = !self.diagnostics,
            Message::ToggleCommunities => self.show_communities = !self.show_communities,
            Message::TogglePeople => self.people = Some(!self.people_visible()),
            Message::ToggleSearch if self.search.is_some() => return self.close_search(),
            Message::ToggleSearch | Message::Find
                if self.pane == Pane::Chat && self.channel.is_some() =>
            {
                self.search.get_or_insert_with(String::new);
                return iced::widget::operation::focus(iced::widget::Id::new("chat-search"));
            }
            Message::Search(value) => self.search = Some(value),
            Message::Latest => {
                self.chat.follows_live = true;
                return scroll_bottom();
            }
            Message::Dismiss => {
                if self.confirmation.take().is_none() && self.error.take().is_none() {
                    if self.show_communities {
                        self.show_communities = false;
                    } else if self.pane == Pane::Chat && self.search.is_some() {
                        return self.close_search();
                    }
                }
            }
            Message::Community(id) => {
                self.show_communities = false;
                self.confirmation = None;
                if self.community != Some(id) {
                    self.federation.peer = None;
                    self.community = Some(id);
                    self.members.clear();
                    self.invitations.clear();
                    self.issued = None;
                    self.draft = Draft::default();
                    let open = self.open_channel(self.first_text(id));
                    return Task::batch([open, self.manage()]);
                }
            }
            Message::Channel(id) => return self.open_channel(Some(id)),
            Message::Pane(pane) => {
                self.confirmation = None;
                self.show_communities = false;
                self.pane = pane;
                self.error = None;
                let load = match pane {
                    Pane::Manage | Pane::Channels | Pane::Members => self.manage(),
                    Pane::Sessions => Task::batch([self.sessions(), self.load_external_accounts()]),
                    Pane::Discover => self.discover(discovery::Event::RefreshFriends),
                    Pane::Preferences => Task::perform(list_devices(), Message::Devices),
                    _ => Task::none(),
                };
                return Task::batch([load, settings_top()]);
            }
            Message::LocalLine(generation, channel, result)
                if generation == self.generation && self.channel == Some(channel) =>
            {
                self.chat.loading = false;
                match result {
                    Ok(timeline) => {
                        for line in timeline.items {
                            self.chat.lines.insert(line.sequence, line);
                        }
                        self.chat_select(Some((channel, timeline.cursor)));
                    }
                    Err(error) => {
                        self.error = Some(error);
                        self.chat_select(Some((channel, None)));
                    }
                }
                return scroll_bottom();
            }
            Message::LoadedPending(generation, result) if generation == self.generation => {
                match result {
                    Ok(items) => self.chat.pending = items,
                    Err(error) => self.error = Some(error),
                }
                self.flush_pending();
            }
            Message::Chat(generation, event) if generation == self.generation => {
                return self.chat_event(event);
            }
            Message::ChatStopped(generation) if generation == self.generation => {
                if let Some(account) = &mut self.account {
                    if account.status != Status::UnsupportedProtocol {
                        account.status = Status::Reconnecting;
                    }
                    account.socket = None;
                    self.chat.queued.clear();
                    self.chat.requests.clear();
                }
            }
            Message::Compose(value) => {
                if value.len() <= MAX_TEXT_BYTES {
                    self.chat.compose = value;
                }
            }
            Message::Send => return self.queue_message(),
            Message::Queued(generation, pending, result) if generation == self.generation => {
                self.chat.saving = false;
                match result {
                    Ok(()) => {
                        self.chat.pending.push(pending);
                        self.flush_pending();
                        return scroll_bottom();
                    }
                    Err(error) => {
                        if self.channel == Some(pending.channel) && self.chat.compose.is_empty() {
                            self.chat.compose = pending.body;
                        }
                        self.error = Some(error);
                    }
                }
            }
            Message::AckRecorded(generation, key, result) if generation == self.generation => {
                self.chat.queued.remove(&key);
                self.chat.requests.retain(|_, value| *value != key);
                match result {
                    Ok(()) => {
                        self.chat.pending.retain(|pending| pending.key != key);
                        self.flush_pending();
                    }
                    Err(error) => {
                        self.error = Some(error);
                    }
                }
            }
            Message::PendingAction(key, retry) => return self.pending_action(key, retry),
            Message::Older => {
                if let Some((channel, before)) = self.channel.zip(self.chat.before) {
                    self.chat_send(conversation::Command::Older(channel, before));
                }
            }
            Message::Scrolled(follows) if self.search.is_none() => self.chat.follows_live = follows,
            Message::Join(channel) => return self.join(channel),
            Message::Leave => self.end_call(),
            Message::Mic => {
                if let Some(call) = &mut self.call {
                    if !call.microphone && self.prefs.input == "Off" {
                        self.error = Some("Select a microphone in Preferences first.".into());
                        return Task::none();
                    }
                    call.microphone = !call.microphone;
                    call.handle.controls.set_input(if call.microphone {
                        device(&self.prefs.input, true, &self.devices)
                    } else {
                        DeviceSelection::Disabled
                    });
                }
            }
            Message::Mute => {
                if let Some(call) = &mut self.call {
                    call.muted = !call.muted;
                    call.handle.controls.set_muted(call.muted);
                }
            }
            Message::Deafen => {
                if let Some(call) = &mut self.call {
                    call.deafened = !call.deafened;
                    call.handle.controls.set_deafened(call.deafened);
                }
            }
            Message::Gain(id, gain) => {
                if let Some(call) = &mut self.call {
                    call.handle.controls.set_gain(&id, gain);
                    call.gains.insert(id, gain);
                }
            }
            Message::Call(id, event)
                if self.call.as_ref().is_some_and(|call| call.handle.id == id) =>
            {
                if let Some(call) = &mut self.call {
                    match event {
                        call::Event::Joining => call.status = "Joining",
                        call::Event::Connected => call.status = "Connected",
                        call::Event::Recovering => call.status = "Recovering",
                        call::Event::Stats(audio, network) => {
                            call.audio = *audio;
                            call.network = network;
                        }
                        call::Event::Roster(roster) => call.roster = roster,
                        call::Event::Video(event) => {
                            let update = matches!(
                                event,
                                crate::video::Event::Available(false)
                                    | crate::video::Event::Catalog(_)
                                    | crate::video::Event::Failed(..)
                                    | crate::video::Event::AudioFailed(..)
                            );
                            call.video.event(event);
                            if update {
                                call.handle.video.send_replace(call.video.request.clone());
                            }
                        }
                        call::Event::Ended(error) => {
                            self.end_call();
                            self.error = Some(error.into());
                        }
                    }
                }
            }
            Message::CallStopped(id)
                if self.call.as_ref().is_some_and(|call| call.handle.id == id) =>
            {
                self.end_call()
            }
            Message::Pref(preference) => return self.preference(preference),
            Message::Devices(result) => match result {
                Ok(devices) => self.devices = devices,
                Err(error) => self.error = Some(error),
            },
            Message::RefreshDevices => return Task::perform(list_devices(), Message::Devices),
            Message::Remote(
                change @ (remote::Change::DeleteChannel(..)
                | remote::Change::RemoveMember(..)
                | remote::Change::RevokeSession(..)),
            ) => {
                self.confirmation = Some(change);
            }
            Message::Confirm => {
                if let Some(change) = self.confirmation.take() {
                    return self.change(change);
                }
            }
            Message::Remote(change) => return self.change(change),
            Message::RemoteDone(generation, result) if generation == self.generation => {
                return self.remote_done(result);
            }
            Message::AdminField(field, value) => match field {
                AdminField::Community => self.draft.community = value,
                AdminField::Rename => self.draft.rename = value,
                AdminField::Invite => self.draft.invitation = value,
                AdminField::Channel => self.draft.channel = value,
                AdminField::Shortcut => self.shortcut = value,
            },
            Message::ChannelKind(kind) => self.draft.kind = kind,
            Message::ChannelRole(role) => self.draft.minimum = role,
            Message::EditChannel(channel) => {
                if let Some(channel) = self
                    .account
                    .as_ref()
                    .and_then(|account| account.catalog.channel(channel))
                {
                    self.pane = Pane::Channels;
                    self.confirmation = None;
                    self.draft.editing = Some(channel.id);
                    self.draft.channel.clone_from(&channel.name);
                    self.draft.kind = channel.kind;
                    self.draft.minimum = channel.minimum_role;
                    return Task::batch([
                        settings_top(),
                        iced::widget::operation::focus(iced::widget::Id::new("channel-name")),
                    ]);
                }
            }
            Message::CancelEdit => {
                self.draft.editing = None;
                self.draft.channel.clear();
                self.draft.kind = Kind::Text;
                self.draft.minimum = Role::Member;
            }
            Message::SubmitChannel => {
                if let Some(community) = self.community {
                    return self.change(remote::Change::SaveChannel(
                        community,
                        self.draft.editing,
                        self.draft.channel.clone(),
                        self.draft.kind,
                        self.draft.minimum,
                    ));
                }
            }
            Message::Copy(value) => return iced::clipboard::write(value),
            Message::LocalResult(generation, Err(error)) if generation == self.generation => {
                self.error = Some(error)
            }
            Message::PrefSaved(result) => {
                self.prefs_saving = false;
                if let Err(error) = result {
                    self.error = Some(error);
                }
                return self.save_prefs();
            }
            Message::Logout => return self.logout(false),
            Message::LoggedOut(result) => {
                self.busy = false;
                if let Err(error) = result {
                    self.error = Some(error);
                } else if self.error.is_none() {
                    return self.discover_identity_providers();
                }
            }
            Message::WindowResized(width) => self.width = width,
            Message::FocusNext => return iced::widget::operation::focus_next(),
            Message::FocusPrevious => return iced::widget::operation::focus_previous(),
            Message::WindowClosed(id) => {
                if self.prefs.close_to_tray
                    && self
                        .platform
                        .as_ref()
                        .is_some_and(platform::Platform::supports_tray)
                {
                    self.hidden = true;
                    if let Some(call) = &self.call {
                        call.handle.set_visible(false);
                    }
                    return window::set_mode(id, window::Mode::Hidden);
                }
                return self.quit();
            }
            Message::Platform(platform::Action::Show) => {
                self.hidden = false;
                if let Some(call) = &self.call {
                    call.handle.set_visible(true);
                }
                return window::latest().then(|id| {
                    id.map_or(Task::none(), |id| {
                        window::set_mode(id, window::Mode::Windowed)
                            .chain(window::minimize(id, false))
                            .chain(window::gain_focus(id))
                    })
                });
            }
            Message::Platform(platform::Action::Quit) | Message::Quit => return self.quit(),
            #[cfg(windows)]
            Message::UpdateStatus(status) => self.update_status = status,
            Message::Exit => return iced::exit(),
            Message::Tick => {
                self.flush_pending();
                let federation = self.poll_identity_attempt();
                if self.account.as_ref().is_some_and(|a| !a.verified) {
                    return Task::batch([federation, self.verify()]);
                }
                if self
                    .account
                    .as_ref()
                    .is_some_and(|account| account.verified)
                    && Instant::now() >= self.next_sync
                {
                    return Task::batch([federation, self.refresh_catalog()]);
                }
                return federation;
            }
            _ => {}
        }
        Task::none()
    }

    fn authenticate(&mut self) -> Task<Message> {
        if self.busy || self.initializing || self.store.is_none() {
            return Task::none();
        }
        let Some((api, voice_origin)) = self.login_endpoints() else {
            return Task::none();
        };
        let invitation = self
            .form
            .register
            .then(|| self.form.invite.trim().to_owned());
        if self.form.username.trim().is_empty()
            || self.form.password.is_empty()
            || invitation.as_deref() == Some("")
        {
            self.error = Some(
                if self.form.register {
                    "Enter your username, password and invitation code."
                } else {
                    "Enter your username and password."
                }
                .into(),
            );
            return Task::none();
        }
        let username = self.form.username.trim().to_owned();
        let password = std::mem::take(&mut self.form.password);
        let remember = self.form.remember && vault::AVAILABLE;
        self.busy = true;
        self.error = None;
        Task::perform(
            async move {
                let accepted = api
                    .login(username, password, invitation)
                    .await
                    .map_err(describe)?;
                let profile = Profile {
                    origin: api.origin().into(),
                    voice_origin,
                    user: accepted.user,
                    session: accepted.session,
                };
                Ok(Box::new(Login {
                    profile,
                    secret: accepted.token,
                    remember,
                }))
            },
            Message::Authenticated,
        )
    }

    fn login_endpoints(&mut self) -> Option<(Control, String)> {
        let api = match Control::new(&self.form.origin) {
            Ok(api) => api,
            Err(error) => {
                self.error = Some(describe(error));
                return None;
            }
        };
        let voice_origin = if self.form.voice.trim().is_empty() {
            api.default_voice_origin()
        } else {
            self.form.voice.trim().to_owned()
        };
        if relay_client_sdk::control::voice_room_url(&voice_origin, Uuid::nil()).is_err() {
            self.form.show_voice = true;
            self.error = Some("Use a WSS voice server origin, or WS on loopback.".into());
            return None;
        }
        Some((api, voice_origin))
    }

    fn activate(&mut self, login: Login, catalog: Catalog) -> Task<Message> {
        let Ok(api) = Control::new(&login.profile.origin) else {
            return Task::none();
        };
        self.generation += 1;
        let generation = self.generation;
        let store = self.store.clone();
        let profile = login.profile.clone();
        let scope = profile.scope();
        let secret = login.secret.clone();
        let remember = login.remember;
        let writes = Arc::new(Mutex::new(true));
        let community = catalog.communities.first().map(|item| item.id);
        self.account = Some(Account {
            profile: login.profile,
            secret: login.secret,
            api,
            writes: writes.clone(),
            catalog,
            verified: false,
            refreshing: false,
            catalog_ready: false,
            checking: false,
            socket: None,
            status: Status::Connecting,
        });
        self.error = None;
        self.community = community;
        let open = self.open_channel(community.and_then(|id| self.first_text(id)));
        let pending = self.pending();
        let verify = self.verify();
        let remember = if let Some(store) = store.filter(|_| remember) {
            Task::perform(
                async move {
                    let enabled = writes.lock().await;
                    if *enabled {
                        vault::save(scope.clone(), Some(secret))
                            .await
                            .map_err(|_| "Windows could not save this session.".to_owned())?;
                        if let Err(error) = store.save_profile(Some(&profile)).await {
                            let _ = vault::save(scope, None).await;
                            return Err(local_error(error));
                        }
                    }
                    Ok(())
                },
                move |result| Message::LocalResult(generation, result),
            )
        } else {
            Task::none()
        };
        Task::batch([open, pending, verify, remember])
    }

    fn verify(&mut self) -> Task<Message> {
        let Some(account) = self
            .account
            .as_mut()
            .filter(|account| !account.verified && !account.checking)
        else {
            return Task::none();
        };
        account.checking = true;
        let (api, token) = (account.api.clone(), account.secret.clone());
        let generation = self.generation;
        Task::perform(
            async move { api.send(Method::GET, "me", Some(&token), None).await },
            move |result| Message::Verified(generation, result),
        )
    }

    fn refresh_catalog(&mut self) -> Task<Message> {
        let Some(account) = self
            .account
            .as_mut()
            .filter(|account| account.verified && !account.refreshing)
        else {
            return Task::none();
        };
        account.refreshing = true;
        self.next_sync = Instant::now() + Duration::from_secs(15);
        let generation = self.generation;
        Task::perform(
            remote::catalog(account.api.clone(), account.secret.clone()),
            move |result| Message::Catalog(generation, result),
        )
    }

    fn update_catalog(&mut self, result: Result<Catalog, Error>) -> Task<Message> {
        let Some(account) = self.account.as_mut() else {
            return Task::none();
        };
        account.refreshing = false;
        let catalog = match result {
            Ok(catalog) => catalog,
            Err(error) if error.unauthorized() => return self.expired(),
            Err(error) => {
                self.error = Some(describe(error));
                return Task::none();
            }
        };
        let opened_socket =
            account.socket.is_none() && account.status != Status::UnsupportedProtocol;
        let start = if opened_socket {
            let (socket, task) = conversation::start(
                self.generation,
                account.api.realtime_url(),
                account.secret.clone(),
            );
            account.socket = Some(socket);
            task
        } else {
            Task::none()
        };
        account.catalog = catalog.clone();
        account.catalog_ready = true;
        self.chat
            .drafts
            .retain(|id, _| catalog.channel(*id).is_some());
        for pending in &mut self.chat.pending {
            if catalog.channel(pending.channel).is_none() {
                pending.failed = true;
                self.chat.queued.remove(&pending.key);
            }
        }
        let gone = self
            .channel
            .is_some_and(|channel| catalog.channel(channel).is_none());
        let voice_gone = self
            .call
            .as_ref()
            .is_some_and(|call| catalog.channel(call.handle.channel).is_none());
        if voice_gone {
            self.end_call();
        }
        if voice_gone || gone {
            self.error = Some("Access to a channel changed.".into());
        }
        let save = self
            .write(move |store, scope| async move { store.save_catalog(&scope, &catalog).await });
        let previous_community = self.community;
        if self.community.is_none_or(|id| {
            !self.account.as_ref().is_some_and(|account| {
                account
                    .catalog
                    .communities
                    .iter()
                    .any(|entry| entry.id == id)
            })
        }) {
            self.community = self
                .account
                .as_ref()
                .and_then(|account| account.catalog.communities.first())
                .map(|community| community.id);
        }
        if previous_community != self.community {
            self.members.clear();
            self.invitations.clear();
            self.issued = None;
            self.draft = Draft::default();
            self.confirmation = None;
        }
        let member_names = if opened_socket || previous_community != self.community {
            self.manage()
        } else {
            Task::none()
        };
        let active = self.channel;
        let desired = self.community.and_then(|id| self.first_text(id));
        let repair = if gone || (active.is_none() && desired.is_some()) {
            let pane = self.pane;
            let task = self.open_channel(desired);
            self.pane = pane;
            task
        } else if opened_socket {
            self.load_channel(active)
        } else {
            Task::none()
        };
        self.flush_pending();
        Task::batch([start, save, repair, member_names])
    }

    fn first_text(&self, community: Uuid) -> Option<Uuid> {
        self.account
            .as_ref()?
            .catalog
            .channels
            .get(&community)?
            .iter()
            .find(|channel| channel.kind == Kind::Text)
            .map(|channel| channel.id)
    }

    fn load_channel(&self, channel: Option<Uuid>) -> Task<Message> {
        let Some(((channel, store), account)) =
            channel.zip(self.store.clone()).zip(self.account.as_ref())
        else {
            return Task::none();
        };
        let scope = account.profile.scope();
        let generation = self.generation;
        Task::perform(
            async move { store.timeline(&scope, channel).await.map_err(local_error) },
            move |result| Message::LocalLine(generation, channel, result),
        )
    }

    pub fn people_visible(&self) -> bool {
        let width = self.width * 100. / f32::from(self.prefs.scale);
        width >= 830. && self.people.unwrap_or(width >= 1040.)
    }

    fn close_search(&mut self) -> Task<Message> {
        self.search = None;
        self.chat.follows_live = true;
        Task::batch([
            iced::widget::operation::focus(iced::widget::Id::new("composer")),
            scroll_bottom(),
        ])
    }

    fn open_channel(&mut self, channel: Option<Uuid>) -> Task<Message> {
        self.menu.target = None;
        self.show_communities = false;
        self.confirmation = None;
        self.search = None;
        self.pane = Pane::Chat;
        if self.channel == channel {
            return if self.chat.follows_live {
                scroll_bottom()
            } else {
                Task::none()
            };
        }
        if let Some(previous) = self.channel
            && self.has_channel(previous)
            && !self.chat.compose.is_empty()
        {
            self.chat
                .drafts
                .insert(previous, std::mem::take(&mut self.chat.compose));
        }
        self.chat.compose = channel
            .and_then(|id| self.chat.drafts.remove(&id))
            .unwrap_or_default();
        self.chat_select(None);
        self.channel = channel;
        self.chat.lines.clear();
        self.chat.online.clear();
        self.chat.before = None;
        self.chat.loading = channel.is_some();
        self.chat.loaded_history = false;
        self.chat.follows_live = true;
        self.load_channel(channel)
    }

    fn chat_select(&self, channel: Option<(Uuid, Option<u64>)>) {
        self.chat_send(conversation::Command::Select(channel));
    }

    fn chat_send(&self, command: conversation::Command) -> bool {
        self.account
            .as_ref()
            .and_then(|account| account.socket.as_ref())
            .is_some_and(|socket| socket.try_send(command).is_ok())
    }

    fn pending(&self) -> Task<Message> {
        let Some((store, account)) = self.store.clone().zip(self.account.as_ref()) else {
            return Task::none();
        };
        let scope = account.profile.scope();
        let generation = self.generation;
        Task::perform(
            async move { store.pending(&scope).await.map_err(local_error) },
            move |result| Message::LoadedPending(generation, result),
        )
    }

    fn queue_message(&mut self) -> Task<Message> {
        if self.chat.saving {
            return Task::none();
        }
        let Some((channel, store, account)) = self
            .channel
            .zip(self.store.clone())
            .zip(self.account.as_ref())
            .map(|((channel, store), account)| (channel, store, account))
        else {
            return Task::none();
        };
        if account.catalog.channel(channel).is_none() || self.chat.compose.trim().is_empty() {
            return Task::none();
        }
        let pending = Pending {
            key: Uuid::new_v4(),
            channel,
            body: std::mem::take(&mut self.chat.compose),
            failed: false,
        };
        let scope = account.profile.scope();
        let writes = account.writes.clone();
        let generation = self.generation;
        let task_message = pending.clone();
        self.chat.saving = true;
        Task::perform(
            async move {
                let enabled = writes.lock().await;
                if !*enabled {
                    return Err("This session ended.".into());
                }
                store
                    .enqueue(&scope, &task_message)
                    .await
                    .map_err(local_error)
            },
            move |result| Message::Queued(generation, pending.clone(), result),
        )
    }

    fn flush_pending(&mut self) {
        let Some(account) = &self.account else {
            return;
        };
        if !self.online() {
            return;
        }
        for message in &self.chat.pending {
            if self.chat.queued.len() >= 8 {
                break;
            }
            if message.failed
                || self.chat.queued.contains(&message.key)
                || account.catalog.channel(message.channel).is_none()
            {
                continue;
            }
            if !self.chat_send(conversation::Command::Send(message.clone())) {
                break;
            }
            self.chat.queued.insert(message.key);
        }
    }

    fn pending_action(&mut self, key: Uuid, retry: bool) -> Task<Message> {
        if self.chat.queued.contains(&key) {
            return Task::none();
        }
        if retry {
            if let Some(pending) = self
                .chat
                .pending
                .iter_mut()
                .find(|pending| pending.key == key)
            {
                pending.failed = false;
            }
        } else {
            self.chat.pending.retain(|pending| pending.key != key);
        }
        self.write(move |store, scope| async move {
            store
                .flag_pending(&scope, key, retry.then_some(false))
                .await
        })
    }

    fn chat_event(&mut self, event: conversation::Event) -> Task<Message> {
        match event {
            conversation::Event::Status(Status::AuthenticationRequired) => self.expired(),
            conversation::Event::Status(status) => {
                if let Some(account) = &mut self.account {
                    account.status = status;
                    if status != Status::Ready {
                        account.catalog_ready = false;
                    }
                }
                if status == Status::Ready {
                    self.error = None;
                    self.refresh_catalog()
                } else {
                    self.chat.online.clear();
                    Task::none()
                }
            }
            conversation::Event::Protocol(event) => self.envelope(event),
            conversation::Event::Submitted { key, request } => {
                self.chat.requests.insert(request.to_string(), key);
                Task::none()
            }
            conversation::Event::Deferred { key } => {
                self.chat.queued.remove(&key);
                Task::none()
            }
            conversation::Event::CommandFailed => {
                self.error = Some("Chat is busy. Try loading history again.".into());
                Task::none()
            }
        }
    }

    fn envelope(&mut self, event: relay_protocol::v1::Envelope) -> Task<Message> {
        match event.payload {
            Some(Payload::TextCreated(created)) => {
                let Some(message) = created.message else {
                    return Task::none();
                };
                let Ok(channel) = message.channel_id.parse::<Uuid>() else {
                    return Task::none();
                };
                if !self.has_channel(channel) {
                    return Task::none();
                }
                let line = Line::from(message);
                let cursor = line.sequence;
                let notify = self.hidden
                    && self.prefs.notifications
                    && self
                        .account
                        .as_ref()
                        .is_some_and(|a| line.author_id != a.profile.user.id.to_string())
                    && self
                        .notified
                        .is_none_or(|at| at.elapsed() >= Duration::from_secs(10));
                let notification = if notify {
                    self.notified = Some(Instant::now());
                    Task::perform(
                        async {
                            let _ = tokio::task::spawn_blocking(platform::notify).await;
                        },
                        |_| Message::Tick,
                    )
                } else {
                    Task::none()
                };
                let follow = self.channel == Some(channel)
                    && self.chat.loaded_history
                    && self.search.is_none()
                    && self.chat.follows_live;
                if self.channel == Some(channel) {
                    self.insert(line.clone(), false);
                }
                Task::batch([
                    self.record(channel, vec![line], Some(cursor), None),
                    notification,
                    if follow {
                        scroll_bottom()
                    } else {
                        Task::none()
                    },
                ])
            }
            Some(Payload::TextAccepted(ack)) => {
                let Some(message) = ack.message else {
                    return Task::none();
                };
                let Ok(channel) = message.channel_id.parse::<Uuid>() else {
                    return Task::none();
                };
                let Ok(key) = ack.client_message_id.parse::<Uuid>() else {
                    return Task::none();
                };
                if !self.has_channel(channel) {
                    return Task::none();
                }
                let line = Line::from(message);
                if self.channel == Some(channel) {
                    self.insert(line.clone(), false);
                }
                self.record(channel, vec![line], None, Some(key))
            }
            Some(Payload::TextHistory(history)) => {
                let Ok(channel) = history.channel_id.parse::<Uuid>() else {
                    return Task::none();
                };
                if !self.has_channel(channel) {
                    return Task::none();
                }
                let lines = history
                    .messages
                    .into_iter()
                    .map(Line::from)
                    .collect::<Vec<_>>();
                let initial = !self.chat.loaded_history;
                if self.channel == Some(channel) {
                    self.chat.before = history.next_before;
                    self.chat.loading = false;
                    self.chat.loaded_history = true;
                    for line in &lines {
                        self.insert(line.clone(), !initial);
                    }
                }
                Task::batch([
                    self.record(channel, lines, None, None),
                    if initial && self.channel == Some(channel) {
                        scroll_bottom()
                    } else {
                        Task::none()
                    },
                ])
            }
            Some(Payload::TextPresence(presence))
                if presence.channel_id.parse::<Uuid>().ok() == self.channel =>
            {
                self.chat.online = presence.user_ids.into_iter().collect();
                Task::none()
            }
            Some(Payload::TextSubscription(subscription)) if subscription.active => {
                let Ok(channel) = subscription.channel_id.parse::<Uuid>() else {
                    return Task::none();
                };
                if self.has_channel(channel) {
                    self.record(channel, Vec::new(), Some(subscription.cursor), None)
                } else {
                    Task::none()
                }
            }
            Some(Payload::RealtimeError(error)) => {
                if error.fatal {
                    // The SDK retains pending commands across transport recovery.
                    return Task::none();
                }
                if let Some(key) = self.chat.requests.remove(&event.message_id) {
                    self.chat.queued.remove(&key);
                    if let Some(pending) = self
                        .chat
                        .pending
                        .iter_mut()
                        .find(|pending| pending.key == key)
                    {
                        pending.failed = true;
                    }
                    return self.write(move |store, scope| async move {
                        store.flag_pending(&scope, key, Some(true)).await
                    });
                }
                if let Some(channel) = error.channel_id.and_then(|id| id.parse().ok()) {
                    if let Some(account) = &mut self.account {
                        for channels in account.catalog.channels.values_mut() {
                            channels.retain(|item| item.id != channel);
                        }
                    }
                    if self.channel == Some(channel) {
                        let _ = self.open_channel(None);
                    }
                    for pending in self
                        .chat
                        .pending
                        .iter_mut()
                        .filter(|item| item.channel == channel)
                    {
                        pending.failed = true;
                        self.chat.queued.remove(&pending.key);
                    }
                    if let Some(call) = &self.call
                        && call.handle.channel == channel
                    {
                        self.end_call();
                    }
                    self.error = Some("Access to this channel ended.".into());
                    return Task::batch([
                        self.write(move |store, scope| async move {
                            store.remove_channel(&scope, channel).await
                        }),
                        self.refresh_catalog(),
                    ]);
                }
                if error.code == "invalid_cursor" {
                    return self.reset_timeline();
                } else if error.code == "not_found" {
                    return self.refresh_catalog();
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn reset_timeline(&mut self) -> Task<Message> {
        let Some(((channel, store), account)) = self
            .channel
            .zip(self.store.clone())
            .zip(self.account.as_ref())
        else {
            return Task::none();
        };
        self.chat_select(None);
        self.chat.lines.clear();
        self.chat.before = None;
        self.chat.loaded_history = false;
        self.chat.loading = true;
        let scope = account.profile.scope();
        let writes = account.writes.clone();
        let generation = self.generation;
        Task::perform(
            async move {
                let enabled = writes.lock().await;
                if *enabled {
                    store
                        .reset_timeline(&scope, channel)
                        .await
                        .map_err(local_error)?;
                }
                Ok(Timeline::default())
            },
            move |result| Message::LocalLine(generation, channel, result),
        )
    }

    fn insert(&mut self, line: Line, older: bool) {
        self.chat.lines.insert(line.sequence, line);
        while self.chat.lines.len() > MAX_VISIBLE {
            if older {
                self.chat.lines.pop_last();
            } else {
                self.chat.lines.pop_first();
            }
        }
    }

    fn has_channel(&self, channel: Uuid) -> bool {
        self.account
            .as_ref()
            .is_some_and(|account| account.catalog.channel(channel).is_some())
    }

    fn record(
        &self,
        channel: Uuid,
        lines: Vec<Line>,
        cursor: Option<u64>,
        ack: Option<Uuid>,
    ) -> Task<Message> {
        let Some((store, account)) = self.store.clone().zip(self.account.as_ref()) else {
            return Task::none();
        };
        let scope = account.profile.scope();
        let writes = account.writes.clone();
        let generation = self.generation;
        Task::perform(
            async move {
                let enabled = writes.lock().await;
                if !*enabled {
                    return Ok(());
                }
                store
                    .record(&scope, channel, lines, cursor, ack)
                    .await
                    .map_err(local_error)
            },
            move |result| {
                ack.map_or_else(
                    || Message::LocalResult(generation, result.clone()),
                    |key| Message::AckRecorded(generation, key, result.clone()),
                )
            },
        )
    }

    fn write<F, Fut>(&self, action: F) -> Task<Message>
    where
        F: FnOnce(SettingsStore, Scope) -> Fut + Send + 'static,
        Fut: Future<Output = anyhow::Result<()>> + Send + 'static,
    {
        let Some((store, account)) = self.store.clone().zip(self.account.as_ref()) else {
            return Task::none();
        };
        let scope = account.profile.scope();
        let writes = account.writes.clone();
        let generation = self.generation;
        Task::perform(
            async move {
                let enabled = writes.lock().await;
                if *enabled {
                    action(store, scope).await.map_err(local_error)
                } else {
                    Ok(())
                }
            },
            move |result| Message::LocalResult(generation, result),
        )
    }

    fn join(&mut self, channel: Uuid) -> Task<Message> {
        if self.quitting {
            return Task::none();
        }
        if self
            .call
            .as_ref()
            .is_some_and(|call| call.handle.channel == channel)
        {
            self.pane = Pane::Voice;
            return Task::none();
        }
        let Some(account) = self.account.as_ref().filter(|_| self.online()) else {
            self.error = Some("Connect to the server before joining voice.".into());
            return Task::none();
        };
        let Some(item) = account
            .catalog
            .channel(channel)
            .filter(|item| item.kind == Kind::Voice)
        else {
            return Task::none();
        };
        let controls = Arc::new(AudioControls::new(AudioSettings {
            input: DeviceSelection::Disabled,
            output: device(&self.prefs.output, false, &self.devices),
            processing: self.processing(),
        }));
        controls.set_push_to_talk(self.prefs.push_to_talk);
        self.call_id += 1;
        let start = call::start(
            self.call_id,
            &account.profile,
            account.secret.clone(),
            item.community_id,
            channel,
            controls,
        );
        match start {
            Ok((handle, task)) => {
                self.end_call();
                if let Some(platform) = &self.platform {
                    platform.target(Some(&handle.controls));
                }
                self.call = Some(ActiveCall {
                    handle,
                    status: "Joining",
                    microphone: false,
                    muted: false,
                    deafened: false,
                    audio: AudioState::default(),
                    network: NetworkStats::default(),
                    gains: HashMap::new(),
                    roster: Vec::new(),
                    video: crate::video::ViewState::default(),
                });
                self.pane = Pane::Voice;
                self.error = None;
                Task::batch([task, self.manage()])
            }
            Err(_) => {
                self.error = Some("Check the voice server address and your session.".into());
                Task::none()
            }
        }
    }

    fn end_call(&mut self) {
        self.menu.target = None;
        if let Some(platform) = &self.platform {
            platform.target(None);
        }
        self.call = None;
    }

    fn processing(&self) -> ProcessingOptions {
        ProcessingOptions {
            noise_suppression: self.prefs.noise,
            echo_cancellation: self.prefs.echo,
            ..ProcessingOptions::default()
        }
    }

    fn preference(&mut self, preference: Pref) -> Task<Message> {
        let input = matches!(&preference, Pref::Input(_));
        let output = matches!(&preference, Pref::Output(_));
        let processing = matches!(&preference, Pref::Noise(_) | Pref::Echo(_));
        match preference {
            Pref::ReduceMotion(value) => self.prefs.reduce_motion = value,
            Pref::Dark(value) => self.prefs.dark = value,
            Pref::Scale(value) => self.prefs.scale = value.clamp(85, 135),
            Pref::Tray(value) => self.prefs.close_to_tray = value,
            Pref::Notifications(value) => self.prefs.notifications = value,
            Pref::PushToTalk(value) => {
                self.prefs.push_to_talk = value;
                self.configure_shortcut();
            }
            Pref::Shortcut => {
                self.prefs.shortcut = self.shortcut.trim().to_owned();
                self.configure_shortcut();
            }
            Pref::Input(value) => self.prefs.input = value,
            Pref::Output(value) => self.prefs.output = value,
            Pref::Noise(value) => self.prefs.noise = value,
            Pref::Echo(value) => self.prefs.echo = value,
        }
        if let Some(call) = &mut self.call {
            if output {
                call.handle
                    .controls
                    .set_output(device(&self.prefs.output, false, &self.devices));
            }
            if input && call.microphone {
                call.handle
                    .controls
                    .set_input(device(&self.prefs.input, true, &self.devices));
                call.microphone = self.prefs.input != "Off";
            }
            if processing {
                call.handle.controls.set_processing(ProcessingOptions {
                    noise_suppression: self.prefs.noise,
                    echo_cancellation: self.prefs.echo,
                    ..ProcessingOptions::default()
                });
            }
        }
        self.prefs_dirty = true;
        self.save_prefs()
    }

    fn configure_shortcut(&mut self) {
        if let Some(call) = &self.call {
            call.handle
                .controls
                .set_push_to_talk(self.prefs.push_to_talk);
        }
        if let Some(platform) = &self.platform
            && let Err(error) = platform.configure(self.prefs.push_to_talk, &self.prefs.shortcut)
        {
            self.error = Some(error.into());
        }
    }

    fn save_prefs(&mut self) -> Task<Message> {
        if !self.prefs_dirty || self.prefs_saving {
            return Task::none();
        }
        let Some(store) = self.store.clone() else {
            return Task::none();
        };
        let prefs = self.prefs.clone();
        self.prefs_dirty = false;
        self.prefs_saving = true;
        Task::perform(
            async move { store.save_preferences(&prefs).await.map_err(local_error) },
            Message::PrefSaved,
        )
    }

    fn manage(&self) -> Task<Message> {
        let Some((account, id)) = self
            .account
            .as_ref()
            .filter(|account| account.verified)
            .zip(self.community)
        else {
            return Task::none();
        };
        let manager = self
            .community_role()
            .is_some_and(|role| role >= Role::Admin);
        let generation = self.generation;
        Task::perform(
            remote::manage(account.api.clone(), account.secret.clone(), id, manager),
            move |result| Message::RemoteDone(generation, result),
        )
    }

    fn sessions(&self) -> Task<Message> {
        let Some(account) = self.account.as_ref().filter(|account| account.verified) else {
            return Task::none();
        };
        let generation = self.generation;
        Task::perform(
            remote::sessions(account.api.clone(), account.secret.clone()),
            move |result| Message::RemoteDone(generation, result),
        )
    }

    fn change(&mut self, change: remote::Change) -> Task<Message> {
        if self.remote_busy || !self.online() {
            return Task::none();
        }
        let Some(account) = &self.account else {
            return Task::none();
        };
        self.remote_busy = true;
        let generation = self.generation;
        Task::perform(
            remote::change(account.api.clone(), account.secret.clone(), change),
            move |result| Message::RemoteDone(generation, result),
        )
    }

    fn remote_done(&mut self, result: Result<remote::ViewData, Error>) -> Task<Message> {
        self.remote_busy = false;
        match result {
            Ok(remote::ViewData::Manage(id, members, invitations))
                if Some(id) == self.community =>
            {
                self.members = members;
                self.invitations = invitations;
                Task::none()
            }
            Ok(remote::ViewData::Sessions(sessions)) => {
                self.sessions = Some(sessions);
                Task::none()
            }
            Ok(remote::ViewData::Invitation(invitation)) => {
                self.issued = invitation.token;
                self.manage()
            }
            Ok(remote::ViewData::Updated) => {
                self.error = None;
                self.draft = Draft::default();
                if self.pane == Pane::Sessions {
                    return self.sessions();
                }
                Task::batch([self.refresh_catalog(), self.manage()])
            }
            Ok(_) => Task::none(),
            Err(error) if error.unauthorized() => self.expired(),
            Err(error) => {
                self.error = Some(describe(error));
                Task::none()
            }
        }
    }

    fn expired(&mut self) -> Task<Message> {
        self.error = Some("Your session ended. Sign in again.".into());
        self.logout(true)
    }

    fn logout(&mut self, expired: bool) -> Task<Message> {
        let federation = self.cancel_identity_attempt();
        let Some(mut account) = self.account.take() else {
            return Task::none();
        };
        account.socket = None;
        let Some(store) = self.store.clone() else {
            return Task::none();
        };
        self.generation += 1;
        self.end_call();
        self.busy = true;
        self.channel = None;
        self.community = None;
        self.chat = Chat::default();
        self.discovery = discovery::Discovery::default();
        self.confirmation = None;
        self.draft = Draft::default();
        self.search = None;
        self.show_communities = false;
        self.members.clear();
        self.invitations.clear();
        self.issued = None;
        self.sessions = None;
        self.federation.accounts = None;
        self.federation.updating = false;
        self.federation.password.clear();
        self.federation.confirm_unlink = None;
        self.federation.peer = None;
        if !self.form.managed_server {
            self.form.origin.clone_from(&account.profile.origin);
            self.form.voice.clone_from(&account.profile.voice_origin);
            self.form.show_voice = !self.form.voice.is_empty();
        }
        self.form
            .username
            .clone_from(&account.profile.user.username);
        let scope = account.profile.scope();
        let logout = Task::perform(
            async move {
                let mut enabled = account.writes.lock().await;
                *enabled = false;
                let cleared = store.purge(&scope).await.map_err(local_error);
                let credential = vault::save(scope, None)
                    .await
                    .map_err(|_| "Windows could not remove the saved credential.".to_owned());
                drop(enabled);
                let result = if expired {
                    Ok(())
                } else {
                    account
                        .api
                        .send::<()>(
                            Method::DELETE,
                            "sessions/current",
                            Some(&account.secret),
                            None,
                        )
                        .await
                };
                cleared?;
                credential?;
                match result {
                Ok(()) | Err(Error::Rejected { status: 401 | 404, .. }) => Ok(()),
                Err(_) => Err("Signed out locally. The server was unreachable, so its session may still need revocation.".into()),
            }
            },
            Message::LoggedOut,
        );
        Task::batch([federation, logout])
    }

    fn quit(&mut self) -> Task<Message> {
        if self.quitting {
            return Task::none();
        }
        self.quitting = true;
        #[cfg(windows)]
        if let Some(updates) = &self.updates {
            updates.request_exit(self.call.is_some());
        }
        let federation = self.cancel_identity_attempt();
        self.end_call();
        if let Some(account) = &mut self.account {
            account.socket = None;
        }
        let exit = Task::perform(
            async { tokio::time::sleep(Duration::from_millis(400)).await },
            |()| Message::Exit,
        );
        Task::batch([federation, exit])
    }
}

pub fn scroll_id() -> iced::widget::Id {
    iced::widget::Id::new(CHAT_SCROLL)
}

fn settings_top() -> Task<Message> {
    iced::widget::operation::snap_to(
        "settings-page",
        iced::widget::scrollable::RelativeOffset::START,
    )
}

fn scroll_bottom() -> Task<Message> {
    iced::widget::operation::snap_to_end(scroll_id())
}

async fn load() -> Result<Box<Boot>, String> {
    let server = ServerConfig::load().await;
    let store = SettingsStore::open().await.map_err(local_error)?;
    let preferences = store.preferences().await.map_err(local_error)?;
    let restored = if let Some(profile) = store.restore_profile().await.map_err(local_error)?
        && server.allows_session(&profile.origin)
    {
        let scope = profile.scope();
        match vault::read(scope.clone()).await {
            Ok(Some(secret)) => {
                let catalog = store.catalog(&scope).await.map_err(local_error)?;
                Some((
                    Login {
                        profile,
                        secret,
                        remember: false,
                    },
                    catalog,
                ))
            }
            _ => None,
        }
    } else {
        None
    };
    Ok(Box::new(Boot {
        store,
        preferences,
        server,
        restored,
    }))
}

async fn list_devices() -> Result<Vec<devices::AudioDevice>, String> {
    tokio::task::spawn_blocking(devices::list_devices)
        .await
        .map_err(|_| "Could not enumerate audio devices.".to_owned())?
        .map_err(|_| "Could not enumerate audio devices.".into())
}

pub fn device_label(device: &devices::AudioDevice) -> String {
    format!("{} · {}", device.name, device.id)
}

fn device(value: &str, input: bool, devices: &[devices::AudioDevice]) -> DeviceSelection {
    if value == "Follow system output" {
        return DeviceSelection::Default;
    }
    if value == "Current system output" || value == "System microphone" {
        return DeviceSelection::PinnedDefault;
    }
    devices
        .iter()
        .find(|device| device_label(device) == value)
        .map(|device| device.id.clone())
        .or_else(|| value.rsplit_once(" · ").and_then(|(_, id)| id.parse().ok()))
        .map_or(DeviceSelection::Disabled, |id| {
            if input && value == "Off" {
                DeviceSelection::Disabled
            } else {
                DeviceSelection::Fixed(id)
            }
        })
}

fn local_error(error: anyhow::Error) -> String {
    if error.to_string() == "The pending message queue is full" {
        error.to_string()
    } else {
        "Local data could not be read or saved. Check available disk space and permissions.".into()
    }
}

fn describe(error: Error) -> String {
    match error {
        Error::Rejected { status: 401, .. } => {
            "The username or password was rejected, or your session expired.".into()
        }
        Error::Rejected { code, .. } if code == "password_registration_disabled" => {
            "This server requires a provider for new accounts. Use the provider sign-in options."
                .into()
        }
        Error::Rejected {
            status: 403 | 404, ..
        } => "You do not have access to that item, or it no longer exists.".into(),
        Error::Rejected { code, .. } if code == "invalid_invitation" => {
            "The invitation is invalid, expired, or already used.".into()
        }
        Error::Rejected { code, .. } if code == "invalid_username" => {
            "Use 3–32 letters, digits, or underscores for your username.".into()
        }
        Error::Rejected { code, .. } if code == "invalid_password" => {
            "Use a password with at least 15 characters.".into()
        }
        Error::Rejected { status: 409, .. } => {
            "That item already exists or a server limit has been reached.".into()
        }
        Error::Rejected { status: 429, .. } => {
            "Too many requests. Wait a moment and try again.".into()
        }
        error => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_menu_closes_before_search_and_stops_animating() {
        let mut app = App::new(None);
        app.search = Some("map".into());
        drop(app.update(Message::ShowMenu(MenuTarget::Message(2))));
        assert!(app.menu.offset > 0.);
        drop(app.update(Message::MenuFrame(
            Instant::now() + Duration::from_millis(200),
        )));
        assert_eq!(app.menu.offset, 0.);
        drop(app.update(Message::Dismiss));
        assert!(app.menu.target.is_none());
        assert_eq!(app.search.as_deref(), Some("map"));
        app.prefs.reduce_motion = true;
        drop(app.update(Message::ShowMenu(MenuTarget::Message(2))));
        assert_eq!(app.menu.offset, 0.);
    }

    #[test]
    fn find_refocuses_existing_search_and_escape_returns_to_live_chat() {
        let mut app = App::new(None);
        drop(app.update(Message::Find));
        assert!(app.search.is_none());
        app.channel = Some(Uuid::new_v4());
        app.chat.compose = "unfinished message".into();
        drop(app.update(Message::Find));
        assert_eq!(app.search.as_deref(), Some(""));
        drop(app.update(Message::Search("map".into())));
        drop(app.update(Message::Find));
        assert_eq!(app.search.as_deref(), Some("map"));
        drop(app.update(Message::Dismiss));
        assert!(app.search.is_none());
        assert!(app.chat.follows_live);
        assert_eq!(app.chat.compose, "unfinished message");
    }

    #[test]
    fn dismiss_closes_one_layer_at_a_time() {
        let mut app = App::new(None);
        app.search = Some("message".into());
        app.error = Some("Disconnected".into());
        app.confirmation = Some(remote::Change::RevokeSession(Uuid::new_v4()));
        drop(app.update(Message::Dismiss));
        assert!(app.confirmation.is_none());
        assert!(app.error.is_some());
        drop(app.update(Message::Dismiss));
        assert!(app.error.is_none());
        assert!(app.search.is_some());
    }

    #[test]
    fn jump_to_latest_resumes_following_the_channel() {
        let mut app = App::new(None);
        app.channel = Some(Uuid::new_v4());
        drop(app.update(Message::Scrolled(false)));
        assert!(!app.chat.follows_live);
        drop(app.update(Message::Latest));
        assert!(app.chat.follows_live);
        drop(app.update(Message::Find));
        drop(app.update(Message::Scrolled(false)));
        assert!(app.chat.follows_live);
    }

    #[test]
    fn cancel_edit_preserves_unrelated_community_input() {
        let mut app = App::new(None);
        app.draft.editing = Some(Uuid::new_v4());
        app.draft.channel = "private room".into();
        app.draft.minimum = Role::Admin;
        app.draft.kind = Kind::Voice;
        app.draft.community = "weekend crew".into();
        drop(app.update(Message::CancelEdit));
        assert!(app.draft.editing.is_none());
        assert!(app.draft.channel.is_empty());
        assert_eq!(app.draft.minimum, Role::Member);
        assert_eq!(app.draft.kind, Kind::Text);
        assert_eq!(app.draft.community, "weekend crew");
    }
}
