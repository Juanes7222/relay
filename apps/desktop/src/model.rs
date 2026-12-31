use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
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
    devices::{
        self, AudioControls, AudioSettings, AudioState, AudioTest, CallCue, CallSounds,
        DeviceSelection, TestKind,
    },
};
use relay_protocol::v1::{MAX_TEXT_BYTES, VoiceAudioState, envelope::Payload};
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;

pub(crate) mod activity;
pub(crate) mod discovery;
pub(crate) mod federation;
pub(crate) mod files;
pub(crate) mod identity;
#[cfg(test)]
mod login_tests;
pub(crate) mod message_tools;
pub(crate) mod player;
#[cfg(test)]
mod settings_tests;
pub(crate) mod slash;
pub(crate) mod thumbnail;
pub(crate) mod voice_shortcuts;

use crate::{
    cache::{Catalog, Line, Pending, Profile, ProfileSetup, Scope, Timeline},
    call, conversation, platform, remote,
    server_config::ServerConfig,
    settings::{Preferences, SettingsStore},
    vault,
};

const MAX_VISIBLE: usize = 160;
const CHAT_SCROLL: &str = "relay.conversation";

#[derive(Clone)]
pub enum Message {
    Player(window::Id, player::Action),
    Video(crate::video::Action),
    VideoThumbnail(u64, crate::video::Thumbnail),
    VideoSources(u64, Result<Vec<crate::video::Source>, String>),
    OpenShortcutCamera(u64),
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
    Catalog(u64, u64, Result<Catalog, Error>),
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
    PeopleSettled(bool),
    ToggleSearch,
    Find,
    Latest,
    Search(String),
    SearchHistory(bool),
    SearchResults(u64, u64, Result<relay_protocol::control::TextPage, Error>),
    ReplyTo(u64),
    EditText(u64),
    FinishTextEdit(
        u64,
        Uuid,
        Uuid,
        Result<relay_protocol::v1::TextMessage, Error>,
    ),
    CancelComposerAction,
    Files(files::Event),
    JumpToText(u64),
    TextContextLoaded(
        u64,
        u64,
        u64,
        Result<relay_protocol::control::TextPage, Error>,
    ),
    TextRevisionsLoaded(
        u64,
        Uuid,
        Result<Vec<relay_protocol::v1::TextMessage>, Error>,
    ),
    Dismiss,
    Diagnostics,
    ConnectionDetails,
    Confirm,
    CheckMinimized(window::Id),
    WindowFocused(window::Id),
    Minimized(bool),
    Channel(Uuid),
    Pane(Pane),
    Chat(u64, conversation::Event),
    ChatStopped(u64),
    Compose(String),
    Slash(slash::Event),
    Send,
    Queued(u64, Pending, Result<(), String>),
    AckRecorded(u64, Uuid, Result<(), String>),
    PendingAction(Uuid, bool),
    Older,
    Scrolled(bool),
    Call(u64, call::Event),
    CallStopped(u64),
    Join(Uuid),
    JoinDirect(Uuid),
    Leave,
    Mic,
    Mute,
    Deafen,
    VoiceShortcut(crate::voice_shortcuts::Chord),
    ShortcutModifiers(iced::keyboard::Modifiers),
    UnsupportedShortcutKey,
    EditVoiceShortcut(voice_shortcuts::Edit),
    Gain(String, f32),
    Pref(Pref),
    Devices(Result<Vec<devices::AudioDevice>, String>),
    RefreshDevices,
    StartAudioTest(TestKind),
    StopAudioTest,
    AudioTestTick,
    Identity(identity::Target, identity::Event),
    Picture(u64, Uuid, Option<(iced::widget::image::Handle, bool)>),
    LoadMotion(Uuid, bool, bool),
    MotionLoaded(
        u64,
        Uuid,
        Option<std::sync::Arc<[iced::widget::image::Handle]>>,
    ),
    Roster(u64, Uuid, Result<Vec<Member>, Error>),
    HoverImage(bool),
    DropImage(std::path::PathBuf),
    Remote(remote::Change),
    RemoteDone(u64, Result<remote::ViewData, Error>),
    Changed(u64, Result<remote::ViewData, Error>),
    NewChannel(Kind),
    UseInvite(bool),
    AdminField(AdminField, String),
    ChannelKind(Kind),
    ChannelRole(Role),
    EditChannel(Uuid),
    CancelEdit,
    SubmitChannel,
    Copy(String),
    CopyInvite,
    LocalResult(u64, Result<(), String>),
    PrefSaved(Result<(), String>),
    Logout,
    LoggedOut(Result<(), String>),
    Tick,
    TextActivity(
        u64,
        Result<Vec<relay_protocol::control::TextActivity>, Error>,
    ),
    MarkChannelRead(Uuid),
    ChannelAlerts(Uuid, crate::settings::ChannelAlerts),
    Mention(String),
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
    JoinCommunity,
    Channels,
    Commands,
    Members,
    Preferences,
    Shortcuts,
    Appearance,
    Desktop,
    Profile,
    Connections,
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
    #[cfg(windows)]
    OverlayEnabled(bool),
    #[cfg(windows)]
    OverlayCorner(crate::overlay::Corner),
    #[cfg(windows)]
    OverlayCameras(bool),
}

#[derive(Clone, Copy)]
pub enum AdminField {
    Community,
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

pub struct IssuedInvite {
    pub id: Uuid,
    pub code: String,
    pub copied: bool,
}

pub struct Draft {
    pub community: String,
    pub invitation: String,
    pub use_invite: bool,
    pub entering: Option<Uuid>,
    pub creating_channel: bool,
    pub channel: String,
    pub editing: Option<Uuid>,
    pub kind: Kind,
    pub minimum: Role,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            community: String::new(),
            invitation: String::new(),
            use_invite: false,
            entering: None,
            creating_channel: false,
            channel: String::new(),
            editing: None,
            kind: Kind::Text,
            minimum: Role::Member,
        }
    }
}

impl Draft {
    fn reset_channel(&mut self) {
        self.creating_channel = false;
        self.editing = None;
        self.channel.clear();
        self.kind = Kind::Text;
        self.minimum = Role::Member;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ChatRow {
    Outgoing(Uuid),
    Posted(u64),
}

#[derive(Default)]
pub struct Chat {
    pub tools: message_tools::State,
    pub files: files::State,
    pub lines: BTreeMap<u64, Line>,
    pub pending: Vec<Pending>,
    requests: HashMap<String, Uuid>,
    queued: HashSet<Uuid>,
    // Keep the durable outbox entry until SQLite records the acknowledgement.
    accepted: HashMap<Uuid, u64>,
    arrivals: VecDeque<(ChatRow, Instant)>,
    pub online: HashSet<Uuid>,
    pub before: Option<u64>,
    loaded_history: bool,
    pub loading: bool,
    pub follows_live: bool,
    pub compose: String,
    drafts: HashMap<Uuid, String>,
    saving: bool,
}

impl Chat {
    fn arrive(&mut self, row: ChatRow, at: Instant) {
        const MAX_ARRIVALS: usize = 6;
        if self.arrivals.len() == MAX_ARRIVALS {
            self.arrivals.pop_front();
        }
        self.arrivals.push_back((row, at));
    }

    pub fn arrival(&self, row: ChatRow) -> Option<Instant> {
        self.arrivals
            .iter()
            .rev()
            .find_map(|&(id, at)| (id == row).then_some(at))
    }

    fn accept(&mut self, key: Uuid, sequence: u64) {
        if self.pending.iter().any(|item| item.key == key) {
            self.accepted.insert(key, sequence);
        }
        // Keep the original animation clock even if the acknowledgement is instant.
        if let Some(start) = self.arrival(ChatRow::Outgoing(key)) {
            self.arrivals.retain(|(id, _)| {
                *id != ChatRow::Posted(sequence) && *id != ChatRow::Outgoing(key)
            });
            self.arrive(ChatRow::Posted(sequence), start);
        }
    }

    pub fn shows_pending(&self, key: Uuid) -> bool {
        !self
            .accepted
            .get(&key)
            .is_some_and(|seq| self.lines.contains_key(seq))
    }
}

pub struct ActiveCall {
    pub handle: call::Call,
    pub status: &'static str,
    connected_once: bool,
    pub microphone: bool,
    pub muted: bool,
    pub deafened: bool,
    pub audio: AudioState,
    pub network: NetworkStats,
    pub latency: VecDeque<(Instant, f64)>,
    pub connection_details: bool,
    pub gains: HashMap<String, f32>,
    pub roster: Vec<String>,
    pub audio_states: HashMap<String, VoiceAudioState>,
    pub presence_change: Option<PresenceChange>,
    pub video: crate::video::ViewState,
}

pub struct PresenceChange {
    pub at: Instant,
    pub joined: Vec<String>,
    pub previous: Vec<String>,
}

impl PresenceChange {
    pub fn left<'a>(&'a self, current: &'a [String]) -> impl Iterator<Item = &'a String> {
        self.previous.iter().filter(|id| !current.contains(id))
    }
}

impl ActiveCall {
    fn update_network(&mut self, observation: Option<(Instant, NetworkStats)>) {
        let Some((at, stats)) = observation else {
            self.network = NetworkStats::default();
            self.latency.clear();
            return;
        };
        self.network = stats;
        let Some(ms) = stats.ice_rtt_ms else {
            self.latency.clear();
            return;
        };
        if let Some(&(last, _)) = self.latency.back() {
            // Audio updates repeat the latest network observation between polls.
            if at <= last {
                return;
            }
            // Avoid drawing a continuous line across missed three-second polls.
            if at.duration_since(last) > Duration::from_secs(7) {
                self.latency.clear();
            }
        }
        if self.latency.len() == 20 {
            self.latency.pop_front();
        }
        self.latency.push_back((at, ms));
    }

    fn output(&self) -> DeviceSelection {
        self.handle.controls.settings().borrow().output.clone()
    }

    pub fn participants(&self) -> &[String] {
        if self.roster.is_empty() {
            &self.audio.participants
        } else {
            &self.roster
        }
    }

    pub fn local_speaking(&self) -> bool {
        self.status == "Connected"
            && self.microphone
            && !self.muted
            && !self.deafened
            && self.audio.input.is_some()
            && !self.audio.waiting_for_input
            && self.audio.talking
            && self.handle.controls.can_transmit()
    }

    pub fn audible(&self, id: &str) -> bool {
        self.status == "Connected"
            && !self.deafened
            && !self
                .audio_states
                .get(id)
                .is_some_and(|state| state.muted || state.deafened)
            && self.gains.get(id) != Some(&0.)
            && self.audio.audible.iter().any(|user| user == id)
    }

    fn update_roster(&mut self, mut users: Vec<String>, initial: bool, at: Instant) {
        users.sort_unstable();
        users.dedup();
        // The SFU sorts by ID. Keep existing seats in order and append newcomers.
        users.sort_by_key(|id| {
            self.roster
                .iter()
                .position(|old| old == id)
                .unwrap_or(usize::MAX)
        });
        // The initial watch value can be empty before the first server snapshot.
        if initial || users.is_empty() || self.roster.is_empty() || self.status != "Connected" {
            self.presence_change = None;
        } else if users != self.roster {
            let joined = users
                .iter()
                .filter(|id| !self.roster.contains(id))
                .cloned()
                .collect();
            self.presence_change = Some(PresenceChange {
                at,
                joined,
                previous: std::mem::take(&mut self.roster),
            });
        }
        self.roster = users;
    }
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
    #[cfg(windows)]
    overlay: crate::overlay::Overlay,
    pub account: Option<Account>,
    pub community: Option<Uuid>,
    pub channel: Option<Uuid>,
    pub pane: Pane,
    pub chat: Chat,
    pub slash: slash::State,
    pub call: Option<ActiveCall>,
    call_sounds: CallSounds,
    pub audio_test: Option<AudioTest>,
    pub members: Vec<Member>,
    pub invitations: Vec<Invitation>,
    pub issued: Option<IssuedInvite>,
    pub sessions: Option<Sessions>,
    pub draft: Draft,
    pub pictures: identity::Pictures,
    pub devices: Vec<devices::AudioDevice>,
    pub refreshing_devices: bool,
    pub shortcut: String,
    pub voice_shortcut_editor: voice_shortcuts::Editor,
    pub width: f32,
    pub show_communities: bool,
    pub people: Option<bool>,
    pub people_animating: bool,
    pub search: Option<String>,
    pub diagnostics: bool,
    pub confirmation: Option<remote::Change>,
    pub offset: time::UtcOffset,
    pub windows: player::Windows,
    pub hidden: bool,
    minimized: bool,
    pub platform: Option<platform::Platform>,
    generation: u64,
    call_id: u64,
    pub activity: activity::Activity,
    chat_focused: bool,
    pub remote_busy: bool,
    catalog_revision: u64,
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
            #[cfg(windows)]
            overlay: crate::overlay::Overlay::default(),
            account: None,
            community: None,
            channel: None,
            pane: Pane::Chat,
            chat: Chat::default(),
            slash: slash::State::default(),
            call: None,
            call_sounds: CallSounds::default(),
            audio_test: None,
            members: Vec::new(),
            invitations: Vec::new(),
            issued: None,
            sessions: None,
            draft: Draft::default(),
            pictures: identity::Pictures::default(),
            devices: Vec::new(),
            refreshing_devices: false,
            shortcut: "F8".into(),
            voice_shortcut_editor: voice_shortcuts::Editor::default(),
            width: 1160.0,
            show_communities: false,
            people: None,
            people_animating: false,
            search: None,
            diagnostics: false,
            confirmation: None,
            offset: time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC),
            windows: player::Windows::default(),
            hidden: false,
            minimized: false,
            platform,
            generation: 0,
            call_id: 0,
            activity: activity::Activity::default(),
            chat_focused: false,
            remote_busy: false,
            catalog_revision: 0,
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
            self.windows.events(),
            if self
                .audio_test
                .as_ref()
                .is_some_and(|test| test.status().active())
            {
                iced::time::every(Duration::from_millis(60)).map(|_| Message::AudioTestTick)
            } else {
                iced::Subscription::none()
            },
        ])
    }

    pub fn online(&self) -> bool {
        self.account
            .as_ref()
            .is_some_and(|a| a.verified && a.catalog_ready && a.status == Status::Ready)
    }

    pub fn motion_enabled(&self) -> bool {
        !self.prefs.reduce_motion && !self.hidden && !self.minimized
    }

    pub fn community_role(&self) -> Option<Role> {
        self.selected_community().map(|community| community.role)
    }

    pub fn current_channel(&self) -> Option<&Channel> {
        self.account.as_ref()?.catalog.channel(self.channel?)
    }

    pub fn is_direct_chat(&self) -> bool {
        self.channel
            .zip(self.account.as_ref())
            .is_some_and(|(channel, account)| account.catalog.is_direct(channel))
    }

    pub fn participant_name(&self, id: &str) -> String {
        let uid = Uuid::parse_str(id).ok();
        self.members
            .iter()
            .find(|member| Some(member.user_id) == uid)
            .map_or_else(
                || format!("Guest {}", id.get(..8).unwrap_or(id)),
                |member| {
                    member
                        .display_name
                        .as_ref()
                        .unwrap_or(&member.username)
                        .clone()
                },
            )
    }

    pub fn update(&mut self, msg: Message) -> Task<Message> {
        // Window geometry changes do not affect media subscriptions or the game overlay.
        if let Message::Player(
            id,
            action @ (player::Action::Moved(_) | player::Action::Resized(_)),
        ) = msg
        {
            return self.player_action(id, action);
        }
        let was_recording = self.voice_shortcut_editor.recording;
        let task = self.update_inner(msg);
        self.mark_visible_text_read();
        if !self.can_test_audio() {
            self.audio_test = None;
        }
        if self.pane != Pane::Shortcuts {
            self.voice_shortcut_editor.recording = false;
        }
        let recording = self.voice_shortcut_editor.recording;
        if was_recording && !recording {
            self.voice_shortcut_editor.error = None;
        }
        if was_recording != recording
            && let Some(platform) = &self.platform
        {
            platform.record_voice_shortcut(recording);
        }
        if !self.chat.arrivals.is_empty()
            && (!self.motion_enabled()
                || self.pane != Pane::Chat
                || self.search.is_some()
                || !self.chat.follows_live)
        {
            self.chat.arrivals.clear();
        }
        if self.people_animating
            && (self.pane != Pane::Chat
                || self.channel.is_none()
                || !self.motion_enabled()
                || !self.people_available())
        {
            self.people_animating = false;
        }
        #[cfg(windows)]
        if let Some(updates) = &self.updates {
            updates.set_call_active(self.call.is_some() || self.quitting);
        }
        self.sync_call_presentation();
        let floating = self
            .call
            .as_ref()
            .is_some_and(|c| c.video.request.floating.is_some());
        if let Some(window) = self.windows.sync(floating) {
            Task::batch([task, window])
        } else {
            task
        }
    }

    fn sync_call_presentation(&mut self) {
        let main_visible = !self.hidden && !self.minimized;
        let room_visible = main_visible && self.pane == Pane::Voice;
        let float = !self.hidden && self.pane != Pane::Voice && self.account.is_some();
        #[cfg(windows)]
        let show_cameras = self.prefs.overlay.enabled
            && self.prefs.overlay.cameras
            && !self.overlay.failed()
            && self.account.is_some();
        #[cfg(not(windows))]
        let show_cameras = false;
        if let Some(call) = &mut self.call {
            let connected = call.status == "Connected";
            if !room_visible || !connected {
                call.presence_change = None;
            }
            call.video
                .present(room_visible, connected && show_cameras, float);
        }
        #[cfg(not(windows))]
        let overlay_visible = false;
        #[cfg(windows)]
        let overlay_visible = {
            let scene = crate::overlay::Scene::for_app(self);
            match self.overlay.sync(scene) {
                Ok(visible) => visible,
                Err(error) => {
                    self.error = Some(format!("The game overlay failed ({error})."));
                    if let Some(call) = &mut self.call {
                        call.video.present(room_visible, false, float);
                    }
                    false
                }
            }
        };
        if let Some(call) = &mut self.call {
            call.handle.set_visible(
                main_visible || overlay_visible || call.video.request.floating.is_some(),
            );
            call.handle.video.send_if_modified(|request| {
                if *request == call.video.request {
                    return false;
                }
                *request = call.video.request.clone();
                true
            });
        }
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
            Message::Player(id, action) => return self.player_action(id, action),
            Message::Video(action) => {
                use crate::video::Action;
                if let Some(call) = &mut self.call {
                    if matches!(action, Action::FindSources | Action::FindCameras) {
                        if !call.video.available
                            || !call.video.request.visible
                            || (call.video.finding && matches!(action, Action::FindSources))
                        {
                            return Task::none();
                        }
                        let id = call.handle.id;
                        let already_finding = call.video.finding;
                        call.video.act(action);
                        if already_finding {
                            return Task::none();
                        }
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
                    let watch = matches!(action, Action::Watch(id) if !call.video.request.watching.contains(&id));
                    let browse = matches!(
                        action,
                        Action::Browse(_) | Action::Filter(_) | Action::Page(_)
                    );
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
                    let id = call.handle.id;
                    let previews = call
                        .video
                        .thumbnails()
                        .map(move |tile| Message::VideoThumbnail(id, tile));
                    if watch || browse {
                        return Task::batch([
                            previews,
                            iced::widget::operation::snap_to(
                                if watch { "voice-room" } else { "video-sources" },
                                iced::widget::scrollable::RelativeOffset::START,
                            ),
                        ]);
                    }
                    return previews;
                }
            }
            Message::OpenShortcutCamera(id)
                if self.pane == Pane::Voice
                    && self.call.as_ref().is_some_and(|call| call.handle.id == id) =>
            {
                return self.update_inner(Message::Video(crate::video::Action::FindCameras));
            }
            Message::VideoThumbnail(id, tile) => {
                if let Some(call) = self.call.as_mut().filter(|call| call.handle.id == id) {
                    call.video.tiles.accept(tile);
                }
            }
            Message::VideoSources(id, result) => {
                if let Some(call) = self.call.as_mut().filter(|call| call.handle.id == id) {
                    call.video.act(crate::video::Action::Sources(result));
                    return call
                        .video
                        .thumbnails()
                        .map(move |tile| Message::VideoThumbnail(id, tile));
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
                self.set_text_query(format!("from:{author}"));
                return self.search_history(false);
            }
            Message::Boot(result) => {
                self.initializing = false;
                match result {
                    Ok(boot) => {
                        self.store = Some(boot.store);
                        self.shortcut.clone_from(&boot.preferences.shortcut);
                        self.prefs = boot.preferences;
                        self.configure_shortcut();
                        self.restore_voice_shortcuts();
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
                            let setup_finished_elsewhere = account.profile.setup
                                == Some(ProfileSetup::ChooseUsername)
                                && !ProfileSetup::provisional_username(&user.username);
                            account.profile.user = user;
                            if setup_finished_elsewhere {
                                account.profile.setup = None;
                                let profile = account.profile.clone();
                                let save = self.write(move |store, _| async move {
                                    store.update_profile(&profile).await
                                });
                                return Task::batch([save, self.refresh_catalog()]);
                            }
                            return self.refresh_catalog();
                        }
                        Ok(_) | Err(Error::Rejected { status: 401, .. }) => return self.expired(),
                        Err(error) => self.error = Some(describe(error)),
                    }
                }
            }
            Message::Catalog(generation, revision, result) if generation == self.generation => {
                // A read started before a successful edit may contain stale data.
                if revision != self.catalog_revision
                    && let Some(account) = self.account.as_mut()
                {
                    account.refreshing = false;
                    return self.refresh_catalog();
                }
                return self.update_catalog(result);
            }
            Message::WindowFocused(id) if id == self.windows.main => {
                self.chat_focused = true;
                self.pictures.paused = false;
                self.minimized = false;
            }
            Message::CheckMinimized(id) if id == self.windows.main => {
                self.chat_focused = false;
                self.pictures.paused = true;
                self.voice_shortcut_editor.recording = false;
                self.voice_shortcut_editor.modifiers = iced::keyboard::Modifiers::empty();
                return window::is_minimized(id)
                    .map(|value| Message::Minimized(value.unwrap_or(false)));
            }
            Message::Minimized(value) => {
                self.minimized = value;
            }
            Message::Diagnostics => {
                self.diagnostics = !self.diagnostics;
                if self.diagnostics {
                    return iced::widget::operation::snap_to(
                        "voice-room",
                        iced::widget::scrollable::RelativeOffset::START,
                    );
                }
            }
            Message::ConnectionDetails => {
                if let Some(call) = &mut self.call {
                    call.connection_details = !call.connection_details;
                }
            }
            Message::ToggleCommunities => self.show_communities = !self.show_communities,
            Message::TogglePeople => {
                self.people = Some(!self.people_visible());
                self.people_animating = self.motion_enabled();
            }
            Message::PeopleSettled(open) => {
                if self.people_animating && open == self.people_visible() {
                    self.people_animating = false;
                    if self.chat.follows_live && self.search.is_none() {
                        return scroll_bottom();
                    }
                }
            }
            Message::ToggleSearch if self.search.is_some() => return self.close_search(),
            Message::Find if self.voice_shortcut_editor.recording => {
                self.voice_shortcut_editor.error = Some("Ctrl+F is reserved for search.".into());
            }
            Message::ToggleSearch | Message::Find
                if self.pane == Pane::Chat && self.channel.is_some() =>
            {
                self.search.get_or_insert_with(String::new);
                return iced::widget::operation::focus(iced::widget::Id::new("chat-search"));
            }
            Message::Search(value) => self.set_text_query(value),
            Message::SearchHistory(more) => return self.search_history(more),
            Message::SearchResults(generation, request, result)
                if generation == self.generation =>
            {
                self.finish_search(request, result);
            }
            Message::ReplyTo(sequence) => return self.reply_to(sequence),
            Message::EditText(sequence) => return self.start_text_edit(sequence),
            Message::FinishTextEdit(generation, channel, edit, result)
                if generation == self.generation =>
            {
                return self.finish_text_edit(channel, edit, result);
            }
            Message::CancelComposerAction => self.cancel_composer_action(),
            Message::Files(event) => return self.file_event(event),
            Message::JumpToText(sequence) => return self.open_message_context(sequence),
            Message::TextContextLoaded(generation, request, sequence, result)
                if generation == self.generation =>
            {
                return self.finish_context(request, sequence, result);
            }
            Message::TextRevisionsLoaded(generation, channel, result)
                if generation == self.generation =>
            {
                return self.finish_message_revisions(channel, result);
            }
            Message::Latest => {
                self.chat.tools.context = None;
                self.chat.follows_live = true;
                return scroll_bottom();
            }
            Message::Dismiss
                if self.pane == Pane::Voice
                    && self
                        .call
                        .as_ref()
                        .is_some_and(|c| c.video.panel != crate::video::Panel::Room) =>
            {
                return self.update_inner(Message::Video(crate::video::Action::Close));
            }
            Message::Dismiss => {
                if self.voice_shortcut_editor.recording {
                    self.voice_shortcut_editor.recording = false;
                    return Task::none();
                }
                if self.confirmation.take().is_none() && self.error.take().is_none() {
                    if self.show_communities {
                        self.show_communities = false;
                    } else if self.pane == Pane::Shortcuts && self.voice_shortcut_editor.open {
                        return self.edit_voice_shortcut(voice_shortcuts::Edit::Cancel);
                    } else if self.pane == Pane::Channels
                        && !self.remote_busy
                        && (self.draft.creating_channel || self.draft.editing.is_some())
                    {
                        return self.update_inner(Message::CancelEdit);
                    } else if self.pane == Pane::Commands
                        && (self.slash.creating || self.slash.editor.editing)
                    {
                        return self.slash_event(slash::Event::Edit(None));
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
                    if self.community != Some(id) {
                        self.pictures.community = Default::default();
                    }
                    self.community = Some(id);
                    self.members.clear();
                    self.invitations.clear();
                    self.issued = None;
                    self.draft = Draft::default();
                    self.slash.reset_management();
                    let open = self.open_channel(self.first_text(id));
                    return Task::batch([open, self.manage()]);
                }
            }
            Message::Channel(id) => return self.open_channel(Some(id)),
            Message::TextActivity(generation, result) if generation == self.generation => {
                return self.apply_text_activity(result);
            }
            Message::MarkChannelRead(id) if self.has_channel(id) => {
                return self.mark_channel_read(id);
            }
            Message::ChannelAlerts(id, mode) => return self.set_channel_alerts(id, mode),
            Message::Mention(username) if self.pane == Pane::Chat && self.channel.is_some() => {
                if self.chat.compose.len() + username.len() + 3 > MAX_TEXT_BYTES {
                    return Task::none();
                }
                if !self.chat.compose.is_empty()
                    && !self.chat.compose.ends_with(char::is_whitespace)
                {
                    self.chat.compose.push(' ');
                }
                self.chat.compose.push('@');
                self.chat.compose.push_str(&username);
                self.chat.compose.push(' ');
                let composer = iced::widget::Id::new("composer");
                return iced::widget::operation::focus(composer.clone())
                    .chain(iced::widget::operation::move_cursor_to_end(composer));
            }
            Message::Pane(pane) => {
                self.confirmation = None;
                self.show_communities = false;
                self.pane = pane;
                if pane != Pane::JoinCommunity {
                    self.draft.entering = None;
                }
                self.error = None;
                let load = match pane {
                    Pane::Manage | Pane::Channels | Pane::Members => self.manage(),
                    Pane::Commands => self.load_slash_settings(),
                    Pane::Chat
                        if self.slash.catalog_idle()
                            && slash::input(&self.chat.compose).is_some() =>
                    {
                        self.load_slash_catalog()
                    }
                    Pane::Profile => self.fetch_pictures(),
                    Pane::Sessions => self.sessions(),
                    Pane::Connections => self.load_external_accounts(),
                    Pane::Discover => self.discover(discovery::Event::RefreshFriends),
                    Pane::Preferences => self.refresh_devices(),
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
                            self.insert(line, false);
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
                self.slash_connection_ended();
            }
            Message::Compose(value) => {
                if self
                    .chat
                    .tools
                    .editing
                    .as_ref()
                    .is_some_and(|edit| edit.saving)
                {
                    return Task::none();
                }
                if value.len() <= MAX_TEXT_BYTES {
                    let entered_slash = slash::input(&self.chat.compose).is_none()
                        && slash::input(&value).is_some();
                    self.chat.compose = value;
                    if entered_slash {
                        return self.load_slash_catalog();
                    }
                }
            }
            Message::Slash(event) => return self.slash_event(event),
            Message::Send => return self.queue_message(),
            Message::Queued(generation, pending, result) if generation == self.generation => {
                self.chat.saving = false;
                match result {
                    Ok(()) => {
                        let visible = self.pane == Pane::Chat
                            && self.channel == Some(pending.channel)
                            && self.search.is_none();
                        if visible && self.motion_enabled() {
                            self.chat
                                .arrive(ChatRow::Outgoing(pending.key), Instant::now());
                        }
                        self.chat.pending.push(pending);
                        self.flush_pending();
                        if visible && self.chat.tools.context.is_none() {
                            self.chat.follows_live = true;
                            return scroll_bottom();
                        }
                    }
                    Err(error) => {
                        if self.channel == Some(pending.channel) && self.chat.compose.is_empty() {
                            self.chat.compose = pending.body;
                            if let Some(sequence) = pending.reply_to {
                                self.chat.tools.reply = self.text_line(sequence).map(|line| {
                                    relay_protocol::v1::TextReply {
                                        sequence,
                                        author_username: line.author.clone(),
                                        excerpt: line.body.chars().take(160).collect(),
                                    }
                                });
                            }
                            if self.chat.compose.starts_with('/') {
                                self.chat.compose.insert(0, '/');
                            }
                        }
                        self.error = Some(error);
                    }
                }
            }
            Message::AckRecorded(generation, key, result) if generation == self.generation => {
                self.chat.queued.remove(&key);
                self.chat.accepted.remove(&key);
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
            Message::Scrolled(follows)
                if self.search.is_none() && self.chat.tools.context.is_none() =>
            {
                self.chat.follows_live = follows
            }
            Message::Join(channel) => return self.join(channel, call::Mode::Group),
            Message::JoinDirect(channel) => return self.join(channel, call::Mode::Direct),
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
                    let cue = if call.muted {
                        CallCue::Mute
                    } else {
                        CallCue::Unmute
                    };
                    self.call_sounds.play(call.output(), cue);
                }
            }
            Message::Deafen => {
                if let Some(call) = &mut self.call {
                    call.deafened = !call.deafened;
                    call.handle.controls.set_deafened(call.deafened);
                    let cue = if call.deafened {
                        CallCue::Deafen
                    } else {
                        CallCue::Undeafen
                    };
                    self.call_sounds.play(call.output(), cue);
                }
            }
            Message::VoiceShortcut(chord) => return self.focused_voice_shortcut(chord),
            Message::ShortcutModifiers(modifiers) => {
                self.voice_shortcut_editor.modifiers = modifiers;
            }
            Message::UnsupportedShortcutKey if self.voice_shortcut_editor.recording => {
                self.voice_shortcut_editor.error = Some(
                    "Try Ctrl or Alt with a letter, number or symbol, or press a function key."
                        .into(),
                );
            }
            Message::EditVoiceShortcut(edit) => return self.edit_voice_shortcut(edit),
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
                        call::Event::WaitingForPeer => call.status = "Waiting for peer",
                        call::Event::Connected => {
                            if call.status != "Connected" {
                                call.update_network(None);
                            }
                            call.status = "Connected";
                            if !std::mem::replace(&mut call.connected_once, true) {
                                self.call_sounds.play(call.output(), CallCue::Join);
                            }
                        }
                        call::Event::Recovering => {
                            call.status = "Recovering";
                            call.latency.clear();
                        }
                        call::Event::Stats(audio, network) => {
                            call.audio = *audio;
                            call.update_network(network);
                        }
                        call::Event::Roster { snapshot, initial } => {
                            call.audio_states = snapshot.audio_states;
                            call.update_roster(snapshot.user_ids, initial, Instant::now())
                        }
                        call::Event::Video(event) => call.video.event(event),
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
            Message::Devices(result) => {
                self.refreshing_devices = false;
                match result {
                    Ok(devices) => self.devices = devices,
                    Err(error) => self.error = Some(error),
                }
            }
            Message::RefreshDevices => return self.refresh_devices(),
            Message::StartAudioTest(kind) => self.start_audio_test(kind),
            Message::StopAudioTest => self.audio_test = None,
            Message::AudioTestTick => {}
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
            Message::LoadMotion(id, round, banner) => return self.fetch_motion(id, round, banner),
            Message::MotionLoaded(generation, id, frames) if generation == self.generation => {
                self.motion_received(id, frames)
            }
            Message::Identity(target, event) => return self.edit_identity(target, event),
            Message::Roster(generation, id, result)
                if self.generation == generation && self.community == Some(id) =>
            {
                match result {
                    Ok(members) => {
                        self.replace_members(members);
                        return self.fetch_pictures();
                    }
                    Err(error) if error.unauthorized() => return self.expired(),
                    Err(_) => {} // Keep the previous roster until the next catalog refresh.
                }
            }
            Message::HoverImage(hovering) => self.pictures.hovering = hovering,
            Message::DropImage(path) => {
                self.pictures.hovering = false;
                return self.dropped(path);
            }
            Message::Picture(generation, id, image) if generation == self.generation => {
                self.picture_received(id, image)
            }
            Message::Remote(change) => return self.change(change),
            Message::RemoteDone(generation, result) if generation == self.generation => {
                return self.remote_done(result);
            }
            Message::AdminField(field, value) => match field {
                AdminField::Community => self.draft.community = value,
                AdminField::Invite => self.draft.invitation = value,
                AdminField::Channel => self.draft.channel = value,
                AdminField::Shortcut => self.shortcut = value,
            },
            Message::UseInvite(join) => {
                self.draft.use_invite = join;
                self.error = None;
                return iced::widget::operation::focus(iced::widget::Id::new("community-input"));
            }
            Message::NewChannel(kind)
                if self.community_role() >= Some(Role::Admin) && !self.remote_busy =>
            {
                if !self.draft.creating_channel {
                    self.draft.reset_channel();
                }
                self.draft.kind = kind;
                self.draft.creating_channel = true;
                self.pane = Pane::Channels;
                self.show_communities = false;
                self.error = None;
                self.confirmation = None;
                return Task::batch([
                    settings_top(),
                    iced::widget::operation::focus(iced::widget::Id::new("channel-name")),
                ]);
            }
            Message::ChannelKind(kind) if self.draft.editing.is_none() => self.draft.kind = kind,
            Message::ChannelRole(role) => self.draft.minimum = role,
            Message::EditChannel(channel) if !self.remote_busy => {
                if let Some(channel) = self
                    .account
                    .as_ref()
                    .and_then(|account| account.catalog.channel(channel))
                {
                    self.pane = Pane::Channels;
                    self.confirmation = None;
                    self.draft.creating_channel = false;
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
                self.draft.reset_channel();
                self.error = None;
                return settings_top();
            }
            Message::Changed(generation, result) if generation == self.generation => {
                self.remote_busy = false;
                return self.remote_done(result);
            }
            Message::SubmitChannel => {
                if let Some(community) = self.community
                    && (self.draft.creating_channel || self.draft.editing.is_some())
                    && self.community_role() >= Some(self.draft.minimum.max(Role::Admin))
                {
                    return self.change(remote::Change::SaveChannel(
                        community,
                        self.draft.editing,
                        self.draft.channel.clone(),
                        self.draft.kind,
                        self.draft.minimum,
                    ));
                }
            }
            Message::CopyInvite => {
                if let Some(invite) = &mut self.issued {
                    invite.copied = true;
                    return iced::clipboard::write(invite.code.clone());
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
                    return window::set_mode(id, window::Mode::Hidden);
                }
                return self.quit();
            }
            Message::Platform(platform::Action::Show) => {
                self.hidden = false;
                self.minimized = false;
                let id = self.windows.main;
                return window::set_mode(id, window::Mode::Windowed)
                    .chain(window::minimize(id, false))
                    .chain(window::gain_focus(id));
            }
            Message::Platform(platform::Action::Quit) | Message::Quit => return self.quit(),
            #[cfg(windows)]
            Message::Platform(platform::Action::RecordVoiceShortcut(action)) => {
                if self.voice_shortcut_editor.recording
                    && let Ok(chord) = self.prefs.voice_shortcuts.get(action).shortcut.parse()
                {
                    self.capture_voice_shortcut(chord);
                }
            }
            #[cfg(windows)]
            Message::Platform(platform::Action::RecordHoldToTalk) => {
                if self.voice_shortcut_editor.recording
                    && let Ok(chord) = self.prefs.shortcut.parse()
                {
                    self.capture_voice_shortcut(chord);
                }
            }
            #[cfg(windows)]
            Message::Platform(platform::Action::VoiceShortcut { call_id, action }) => {
                if self
                    .call
                    .as_ref()
                    .is_some_and(|call| call.handle.id == call_id)
                    && !self.voice_shortcut_editor.recording
                    && self.global_voice_shortcut(action)
                {
                    return self.run_voice_shortcut(action);
                }
            }
            #[cfg(windows)]
            Message::UpdateStatus(status) => self.update_status = status,
            Message::Exit => return iced::exit(),
            Message::Tick => {
                self.flush_pending();
                let federation = self.poll_identity_attempt();
                if self.account.as_ref().is_some_and(|a| !a.verified) {
                    return Task::batch([federation, self.verify()]);
                }
                let activity = self.poll_text_activity();
                let revisions = self.poll_message_revisions();
                if self
                    .account
                    .as_ref()
                    .is_some_and(|account| account.verified)
                    && Instant::now() >= self.next_sync
                {
                    return Task::batch([federation, activity, revisions, self.refresh_catalog()]);
                }
                return Task::batch([federation, activity, revisions]);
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
        let setup = invitation.as_ref().map(|_| ProfileSetup::Customize);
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
                    setup,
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
        let revision = self.catalog_revision;
        Task::perform(
            remote::catalog(account.api.clone(), account.secret.clone()),
            move |result| Message::Catalog(generation, revision, result),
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
                self.error = Some(if self.draft.entering.is_some() {
                    "Membership confirmed. Relay will retry loading the community.".into()
                } else {
                    describe(error)
                });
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
        self.activity.retain(|id| {
            catalog
                .channel(id)
                .is_some_and(|channel| channel.kind == Kind::Text)
        });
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
        if let Some(id) = self.draft.entering.take()
            && self.pane == Pane::JoinCommunity
            && self
                .account
                .as_ref()
                .is_some_and(|a| a.catalog.communities.iter().any(|c| c.id == id))
        {
            self.error = None;
            self.community = Some(id);
            self.pane = if self.community_role() == Some(Role::Owner) {
                Pane::Channels
            } else {
                Pane::Chat
            };
        }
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
        if self.community_role().is_none_or(|role| role < Role::Admin)
            || previous_community != self.community
        {
            self.pictures.community = Default::default();
            self.issued = None;
            self.invitations.clear();
        }
        if self.selected_community().is_some_and(|c| c.is_public) {
            self.issued = None;
        }
        if previous_community != self.community {
            self.members.clear();
            self.draft = Draft::default();
            self.slash.reset_management();
            self.confirmation = None;
        }
        let member_names = if opened_socket || previous_community != self.community {
            self.manage()
        } else if let Some((account, id)) = self.account.as_ref().zip(self.community) {
            let generation = self.generation;
            let api = account.api.clone();
            let token = account.secret.clone();
            Task::perform(
                async move {
                    api.pages(&format!("communities/{id}/members"), &token)
                        .await
                },
                move |result| Message::Roster(generation, id, result),
            )
        } else {
            Task::none()
        };
        let active = self.channel;
        let desired = self.community.and_then(|id| self.first_text(id));
        let repair = if gone
            || previous_community != self.community
            || (active.is_none() && desired.is_some())
        {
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
        let slash = if self.pane == Pane::Commands && self.slash.settings_idle() {
            self.load_slash_settings()
        } else if self.pane == Pane::Chat
            && self.slash.catalog_idle()
            && slash::input(&self.chat.compose).is_some()
        {
            self.load_slash_catalog()
        } else {
            Task::none()
        };
        Task::batch([
            start,
            save,
            repair,
            member_names,
            self.fetch_pictures(),
            slash,
        ])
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

    pub fn people_available(&self) -> bool {
        self.width * 100. / f32::from(self.prefs.scale) >= 830.
    }

    pub fn people_visible(&self) -> bool {
        self.people_available()
            && self
                .people
                .unwrap_or(self.width * 100. / f32::from(self.prefs.scale) >= 1040.)
    }

    fn close_search(&mut self) -> Task<Message> {
        self.search = None;
        self.chat.tools.clear_search();
        self.chat.follows_live = self.chat.tools.context.is_none();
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
        self.chat.tools.clear_search();
        self.chat.follows_live |= self.chat.tools.context.take().is_some();
        self.pane = Pane::Chat;
        if self.channel == channel {
            return if self.chat.follows_live {
                scroll_bottom()
            } else {
                Task::none()
            };
        }
        self.cancel_composer_action();
        self.chat.files.reset_channel();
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
        self.slash.reset_catalog();
        self.chat.arrivals.clear();
        self.chat.lines.clear();
        self.chat.online.clear();
        self.chat.before = None;
        self.chat.loading = channel.is_some();
        self.chat.loaded_history = false;
        self.chat.follows_live = true;
        let slash = if slash::input(&self.chat.compose).is_some() {
            self.load_slash_catalog()
        } else {
            Task::none()
        };
        Task::batch([self.load_channel(channel), slash])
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
        if self.chat.tools.editing.is_some() {
            return self.save_text_edit();
        }
        if self.chat.files.draft.is_some() {
            return self.upload_chat_file();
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
        if self.chat.tools.reply.is_none() && slash::input(&self.chat.compose).is_some() {
            return self.invoke_slash(channel);
        }
        let mut body = std::mem::take(&mut self.chat.compose);
        if body.starts_with("//") {
            body.remove(0);
        }
        let pending = Pending {
            key: Uuid::new_v4(),
            channel,
            body,
            reply_to: self.chat.tools.reply.take().map(|quote| quote.sequence),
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
                    // The initial socket starts from a freshly authenticated catalog.
                    // A reconnect invalidates it and still needs a fresh permission check.
                    if self.account.as_ref().is_some_and(|a| a.catalog_ready) {
                        self.flush_pending();
                        return Task::none();
                    }
                    self.refresh_catalog()
                } else {
                    self.chat.online.clear();
                    self.slash.reset_catalog();
                    Task::none()
                }
            }
            conversation::Event::Protocol(event) => self.envelope(*event),
            conversation::Event::Submitted { key, request } => {
                self.chat.requests.insert(request.to_string(), key);
                Task::none()
            }
            conversation::Event::Deferred { key } => {
                self.chat.queued.remove(&key);
                Task::none()
            }
            conversation::Event::SlashSubmitted { key, request } => {
                self.slash_submitted(key, request);
                Task::none()
            }
            conversation::Event::CommandFailed => {
                self.error = Some("Chat is busy. Try loading history again.".into());
                Task::none()
            }
        }
    }

    fn envelope(&mut self, event: relay_protocol::v1::Envelope) -> Task<Message> {
        if let Some(task) = self.slash_reply(&event) {
            return task;
        }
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
                let follow = self.channel == Some(channel)
                    && self.chat.loaded_history
                    && self.search.is_none()
                    && self.chat.follows_live;
                if self.channel == Some(channel) {
                    self.insert_live(line.clone(), follow);
                }
                Task::batch([
                    self.record(channel, vec![line], Some(cursor), None),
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
                    self.chat.accept(key, line.sequence);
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
                self.chat.online = presence
                    .user_ids
                    .iter()
                    .filter_map(|id| id.parse().ok())
                    .collect();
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
                        account
                            .catalog
                            .direct_threads
                            .retain(|thread| thread.id != channel);
                        self.activity.retain(|id| id != channel);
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
        self.chat.arrivals.clear();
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

    fn insert_live(&mut self, line: Line, follow: bool) {
        // Server echoes can follow an acknowledgement that already inserted this sequence.
        if follow
            && self.pane == Pane::Chat
            && self.motion_enabled()
            && self
                .chat
                .lines
                .last_key_value()
                .is_none_or(|(&last, _)| line.sequence > last)
        {
            self.chat
                .arrive(ChatRow::Posted(line.sequence), Instant::now());
        }
        self.insert(line, false);
    }

    fn insert(&mut self, line: Line, older: bool) {
        if self
            .chat
            .lines
            .get(&line.sequence)
            .is_some_and(|current| current.revision > line.revision)
        {
            return;
        }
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

    fn join(&mut self, channel: Uuid, mode: call::Mode) -> Task<Message> {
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
            mode,
        );
        match start {
            Ok((handle, task)) => {
                self.end_call();
                if let Some(platform) = &self.platform {
                    platform.target(Some((handle.id, &handle.controls)));
                }
                self.call = Some(ActiveCall {
                    handle,
                    status: "Joining",
                    connected_once: false,
                    microphone: false,
                    muted: false,
                    deafened: false,
                    audio: AudioState::default(),
                    network: NetworkStats::default(),
                    latency: VecDeque::new(),
                    connection_details: false,
                    gains: HashMap::new(),
                    roster: Vec::new(),
                    audio_states: HashMap::new(),
                    presence_change: None,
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
        self.diagnostics = false;
        self.menu.target = None;
        if let Some(platform) = &self.platform {
            platform.target(None);
        }
        if let Some(call) = self.call.take()
            && call.connected_once
            && !self.quitting
        {
            self.call_sounds.play(call.output(), CallCue::Leave);
        }
    }

    fn processing(&self) -> ProcessingOptions {
        ProcessingOptions {
            noise_suppression: self.prefs.noise,
            echo_cancellation: self.prefs.echo,
            ..ProcessingOptions::default()
        }
    }

    fn refresh_devices(&mut self) -> Task<Message> {
        if self.refreshing_devices {
            return Task::none();
        }
        self.refreshing_devices = true;
        Task::perform(list_devices(), Message::Devices)
    }

    pub fn can_test_audio(&self) -> bool {
        self.pane == Pane::Preferences
            && self.account.is_some()
            && self.call.is_none()
            && !self.quitting
            && !self.hidden
            && !self.minimized
    }

    fn start_audio_test(&mut self, kind: TestKind) {
        if !self.can_test_audio()
            || self
                .audio_test
                .as_ref()
                .is_some_and(|test| test.status().active())
        {
            return;
        }
        let input = device(&self.prefs.input, true, &self.devices);
        let output = device(&self.prefs.output, false, &self.devices);
        if (kind == TestKind::Microphone && input == DeviceSelection::Disabled)
            || (kind == TestKind::Output && output == DeviceSelection::Disabled)
        {
            return;
        }
        match AudioTest::start(kind, input, output) {
            Ok(test) => self.audio_test = Some(test),
            Err(_) => self.error = Some("Could not start the audio test.".into()),
        }
    }

    fn preference(&mut self, preference: Pref) -> Task<Message> {
        let input = matches!(&preference, Pref::Input(_));
        let output = matches!(&preference, Pref::Output(_));
        if input || output {
            self.audio_test = None;
        }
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
                if self
                    .shortcut
                    .trim()
                    .parse::<crate::voice_shortcuts::Chord>()
                    .ok()
                    .and_then(|chord| self.prefs.voice_shortcuts.find_shortcut(chord))
                    .is_some()
                {
                    self.error = Some("That shortcut is assigned to a call control.".into());
                    return Task::none();
                }
                self.prefs.shortcut = self.shortcut.trim().to_owned();
                self.configure_shortcut();
            }
            Pref::Input(value) => self.prefs.input = value,
            Pref::Output(value) => self.prefs.output = value,
            Pref::Noise(value) => self.prefs.noise = value,
            Pref::Echo(value) => self.prefs.echo = value,
            #[cfg(windows)]
            Pref::OverlayEnabled(value) => self.prefs.overlay.enabled = value,
            #[cfg(windows)]
            Pref::OverlayCorner(value) => self.prefs.overlay.corner = value,
            #[cfg(windows)]
            Pref::OverlayCameras(value) => self.prefs.overlay.cameras = value,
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
            move |result| Message::Changed(generation, result),
        )
    }

    fn remote_done(&mut self, result: Result<remote::ViewData, Error>) -> Task<Message> {
        match result {
            Ok(remote::ViewData::Manage(id, members, invitations))
                if Some(id) == self.community =>
            {
                self.replace_members(members);
                if self.issued.as_ref().is_some_and(|issued| {
                    invitations
                        .iter()
                        .any(|i| i.id == issued.id && i.status != "active")
                }) {
                    self.issued = None;
                }
                self.invitations = invitations;
                self.fetch_pictures()
            }
            Ok(remote::ViewData::Sessions(sessions)) => {
                self.sessions = Some(sessions);
                Task::none()
            }
            Ok(remote::ViewData::Invitation(id, invitation))
                if self
                    .selected_community()
                    .is_some_and(|c| c.id == id && !c.is_public && c.role >= Role::Admin) =>
            {
                self.issued = invitation.token.map(|code| IssuedInvite {
                    id: invitation.id,
                    code,
                    copied: false,
                });
                self.manage()
            }
            Ok(remote::ViewData::Entered(id)) => {
                self.error = None;
                self.draft.community.clear();
                self.draft.invitation.clear();
                if self.pane == Pane::JoinCommunity {
                    self.draft.entering = Some(id);
                }
                self.catalog_revision += 1;
                self.refresh_catalog()
            }
            Ok(remote::ViewData::ChannelSaved(id)) => {
                if Some(id) == self.community {
                    self.draft.reset_channel();
                    self.error = None;
                }
                self.catalog_revision += 1;
                self.refresh_catalog()
            }
            Ok(remote::ViewData::Updated) => {
                self.error = None;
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
        self.pictures = Default::default();
        self.chat = Chat::default();
        self.activity = activity::Activity::default();
        self.slash = slash::State::default();
        self.discovery = discovery::Discovery::default();
        self.confirmation = None;
        self.draft = Draft::default();
        self.search = None;
        self.show_communities = false;
        self.members.clear();
        self.invitations.clear();
        self.issued = None;
        self.remote_busy = false;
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

    pub(super) fn voice_room() -> App {
        use relay_client_sdk::control::{Community, Session};
        let mut app = App::new(None);
        app.prefs.output = "Off".into();
        let community = Uuid::new_v4();
        let room = Uuid::new_v4();
        let profile = Profile {
            origin: "https://example.org".into(),
            voice_origin: "wss://example.org".into(),
            user: User {
                id: Uuid::new_v4(),
                username: "Mira".into(),
                display_name: None,
                picture_id: None,
                banner_id: None,
            },
            session: Session {
                id: Uuid::new_v4(),
                expires_at: 0,
            },
            setup: None,
        };
        let catalog = Catalog {
            direct_threads: Vec::new(),
            communities: vec![Community {
                id: community,
                name: "Club".into(),
                description: None,
                picture_id: None,
                banner_id: None,
                role: Role::Member,
                is_public: false,
            }],
            channels: [(
                community,
                vec![Channel {
                    id: room,
                    community_id: community,
                    name: "Lounge".into(),
                    kind: Kind::Voice,
                    minimum_role: Role::Member,
                }],
            )]
            .into(),
        };
        drop(app.activate(
            Login {
                profile,
                secret: "x".repeat(43),
                remember: false,
            },
            catalog,
        ));
        let account = app.account.as_mut().unwrap();
        account.verified = true;
        account.catalog_ready = true;
        account.status = Status::Ready;
        drop(app.update(Message::Join(room)));
        drop(app.update(Message::Call(app.call_id, call::Event::Connected)));
        app
    }

    #[test]
    fn voice_badges_follow_mute_and_deafen_independently() {
        use crate::view::{HEADPHONE_OFF, MIC_OFF, VOLUME_X, audio_badges};

        let mut app = voice_room();
        let own = app.account.as_ref().unwrap().profile.user.id.to_string();
        let local = |app: &App| audio_badges(app.call.as_ref().unwrap(), &own, true);
        assert_eq!(local(&app), [None; 3]);
        drop(app.update(Message::Mute));
        assert_eq!(local(&app), [Some(MIC_OFF), None, None]);
        drop(app.update(Message::Deafen));
        assert_eq!(local(&app), [Some(MIC_OFF), Some(HEADPHONE_OFF), None]);
        let call = app.call.as_mut().unwrap();
        assert_eq!(audio_badges(call, "guest", false), [None; 3]);
        call.gains.insert("guest".into(), 0.);
        assert_eq!(
            audio_badges(call, "guest", false),
            [None, None, Some(VOLUME_X)]
        );
        drop(app.update(Message::Mute));
        assert_eq!(local(&app), [None, Some(HEADPHONE_OFF), None]);
        drop(app.update(Message::Deafen));
        assert_eq!(local(&app), [None; 3]);
    }

    #[test]
    fn remote_audio_changes_replace_badges_without_rejoining_or_changing_local_volume() {
        use crate::view::{HEADPHONE_OFF, MIC_OFF, VOLUME_X, audio_badges};
        let mut app = voice_room();
        let guest = Uuid::new_v4().to_string();
        let mut snapshot = relay_protocol::v1::VoiceRoster {
            user_ids: vec![guest.clone()],
            supports_audio_state: true,
            ..Default::default()
        };
        let update = |app: &mut App, snapshot| {
            drop(app.update(Message::Call(
                app.call_id,
                call::Event::Roster {
                    snapshot,
                    initial: false,
                },
            )));
            let call = app.call.as_ref().unwrap();
            assert!(call.presence_change.is_none());
            audio_badges(call, &guest, false)
        };
        assert_eq!(update(&mut app, snapshot.clone()), [None; 3]);
        app.call.as_mut().unwrap().audio.audible.push(guest.clone());
        snapshot.audio_states.insert(
            guest.clone(),
            VoiceAudioState {
                muted: true,
                deafened: false,
            },
        );
        assert_eq!(
            update(&mut app, snapshot.clone()),
            [Some(MIC_OFF), None, None]
        );
        let call = app.call.as_mut().unwrap();
        assert!(!call.audible(&guest));
        assert!(!call.muted && !call.deafened);
        call.gains.insert(guest.clone(), 0.);
        snapshot.audio_states.insert(
            guest.clone(),
            VoiceAudioState {
                muted: true,
                deafened: true,
            },
        );
        assert_eq!(
            update(&mut app, snapshot.clone()),
            [Some(MIC_OFF), Some(HEADPHONE_OFF), Some(VOLUME_X)]
        );
        snapshot.audio_states.insert(
            guest.clone(),
            VoiceAudioState {
                muted: false,
                deafened: true,
            },
        );
        assert_eq!(
            update(&mut app, snapshot),
            [None, Some(HEADPHONE_OFF), Some(VOLUME_X)]
        );
        assert_eq!(
            update(&mut app, Default::default()),
            [None, None, Some(VOLUME_X)]
        );
    }

    #[test]
    fn roster_lookup_handles_unordered_pages_and_replacements() {
        let mut app = voice_room();
        let member = |id| Member {
            user_id: Uuid::from_u128(id),
            username: format!("member{id}"),
            display_name: None,
            picture_id: None,
            role: Role::Member,
        };
        app.replace_members(vec![member(9), member(1), member(4)]);
        assert_eq!(
            app.member(&Uuid::from_u128(1).to_string())
                .unwrap()
                .username,
            "member1"
        );
        assert_eq!(
            app.member_by_id(Uuid::from_u128(9)).unwrap().username,
            "member9"
        );
        app.replace_members(vec![member(4)]);
        assert!(app.member_by_id(Uuid::from_u128(9)).is_none());
    }

    #[test]
    fn first_socket_uses_the_fresh_catalog_and_recovery_rechecks_access() {
        let mut app = voice_room();
        drop(app.chat_event(conversation::Event::Status(Status::Ready)));
        assert!(!app.account.as_ref().unwrap().refreshing);
        drop(app.chat_event(conversation::Event::Status(Status::Reconnecting)));
        assert!(!app.online());
        drop(app.chat_event(conversation::Event::Status(Status::Ready)));
        assert!(app.account.as_ref().unwrap().refreshing);
        assert!(!app.online());
    }

    #[test]
    fn identity_editing_keeps_drafts_local_and_scoped() {
        use identity::{Event, Target};
        let mut app = voice_room();
        let community = app.community.unwrap();
        let edit = |event| Message::Identity(Target::Profile, event);
        drop(app.update(edit(Event::Name("a b".into()))));
        assert!(app.pictures.profile.validation(Target::Profile).is_some());
        drop(app.update(edit(Event::Save)));
        assert!(!app.pictures.profile.saving);
        drop(app.update(edit(Event::Name("mira_new".into()))));
        assert!(app.pictures.profile.validation(Target::Profile).is_none());
        assert_eq!(app.account.as_ref().unwrap().profile.user.username, "Mira");
        drop(app.update(Message::Identity(
            Target::Community(community),
            Event::Name("Private".into()),
        )));
        assert!(!app.pictures.community.dirty());
        drop(app.update(edit(Event::Reset)));
        assert!(!app.pictures.profile.dirty());
        drop(app.update(edit(Event::Detail("Mira Blue".into()))));
        drop(app.update(edit(Event::Save)));
        assert!(app.pictures.profile.saving);
        drop(app.update(edit(Event::Reset)));
        assert!(app.pictures.profile.saving);
    }

    #[test]
    fn editors_reset_independently_in_compact_and_wide_windows() {
        let mut app = voice_room();
        app.initializing = false;
        app.call = None;
        app.prefs.reduce_motion = true;
        app.account.as_mut().unwrap().catalog.communities[0].role = Role::Owner;
        app.pictures.profile.detail = Some("Mira Blue".into());
        app.pictures.community.name = Some("Relay Studio".into());
        app.pictures.community.detail = Some("Late night games and music".into());

        app.pane = Pane::Profile;
        app.width = 1150.;
        login_tests::click_in_window(&mut app, "Connections", 780.);
        assert!(app.pane == Pane::Connections);
        login_tests::click_in_window(&mut app, "Devices", 780.);
        assert!(app.pane == Pane::Sessions);
        login_tests::click_in_window(&mut app, "Profile", 780.);
        assert!(app.pane == Pane::Profile);
        assert!(app.pictures.profile.dirty());
        login_tests::click_in_window(&mut app, "Reset", 780.);
        assert!(!app.pictures.profile.dirty());
        assert!(app.pictures.community.dirty());

        app.pane = Pane::Manage;
        app.width = 760.;
        login_tests::click_in_window(&mut app, "Reset", 780.);
        assert!(!app.pictures.community.dirty());
    }

    #[test]
    fn room_changes_preserve_seat_order_and_ignore_initial_or_duplicate_snapshots() {
        let mut app = voice_room();
        let call = app.call.as_mut().unwrap();
        let start = Instant::now();
        let ids = |values: &[&str]| values.iter().map(|id| id.to_string()).collect();
        call.update_roster(vec![], true, start);
        call.update_roster(ids(&["b", "c"]), false, start);
        assert!(call.presence_change.is_none());
        call.update_roster(ids(&["a", "b", "c", "c"]), false, start);
        assert_eq!(call.roster, ["b", "c", "a"]);
        assert_eq!(call.presence_change.as_ref().unwrap().joined, ["a"]);
        call.update_roster(ids(&["b", "a", "c"]), false, start + Duration::from_secs(1));
        assert_eq!(call.presence_change.as_ref().unwrap().at, start);
        call.update_roster(ids(&["a", "b"]), false, start);
        assert!(
            call.presence_change
                .as_ref()
                .unwrap()
                .left(&call.roster)
                .eq(["c"])
        );
        call.update_roster(ids(&["a", "d"]), true, start);
        assert!(call.presence_change.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn local_speaking_stops_on_key_release_even_before_the_next_audio_snapshot() {
        let mut app = voice_room();
        let call = app.call.as_mut().unwrap();
        call.audio.input = Some("wasapi:test".parse().unwrap());
        call.microphone = true;
        call.audio.talking = true;
        call.handle.controls.set_connected(true);
        call.handle.controls.set_push_to_talk(true);
        assert!(!call.local_speaking());
        call.handle.controls.set_talk_key(true);
        assert!(call.local_speaking());
        call.handle.controls.set_talk_key(false);
        assert!(!call.local_speaking());
    }

    #[test]
    fn room_hides_stale_voice_activity_and_does_not_replay_changes_after_navigation() {
        let mut app = voice_room();
        let call = app.call.as_mut().unwrap();
        call.audio.audible.push("a".into());
        assert!(call.audible("a"));
        call.deafened = true;
        assert!(!call.audible("a"));
        call.deafened = false;
        call.gains.insert("a".into(), 0.);
        assert!(!call.audible("a"));
        call.audio.talking = true;
        assert!(!call.local_speaking());
        call.update_roster(vec!["a".into()], true, Instant::now());
        call.update_roster(vec!["a".into(), "b".into()], false, Instant::now());
        assert!(call.presence_change.is_some());
        drop(app.update(Message::Pane(Pane::Chat)));
        assert!(app.call.as_ref().unwrap().presence_change.is_none());
    }

    #[test]
    fn only_new_live_messages_start_an_entry() {
        let mut app = App::new(None);
        let line = |sequence| Line {
            sequence,
            id: sequence.to_string(),
            author_id: "2".into(),
            author: "Theo".into(),
            body: "Good evening".into(),
            unix_ms: 0,
            revision: 0,
            reply: None,
            command_result: false,
            attachment: None,
        };
        app.insert(line(1), false);
        app.insert_live(line(2), false);
        assert!(app.chat.arrivals.is_empty());
        app.insert_live(line(3), true);
        let first = app.chat.arrival(ChatRow::Posted(3));
        assert!(first.is_some());
        app.insert_live(line(3), true);
        app.insert_live(line(1), true);
        assert_eq!(app.chat.arrival(ChatRow::Posted(3)), first);
        app.prefs.reduce_motion = true;
        app.insert_live(line(4), true);
        assert_eq!(app.chat.arrivals.len(), 1);
        assert_eq!(app.chat.lines.len(), 4);
    }

    #[test]
    fn fast_confirmation_keeps_the_original_entry_and_never_renders_two_copies() {
        let mut app = App::new(None);
        let channel = Uuid::new_v4();
        app.channel = Some(channel);
        let key = Uuid::new_v4();
        let pending = Pending {
            channel,
            key,
            body: "Hello".into(),
            reply_to: None,
            failed: false,
        };
        drop(app.update(Message::Queued(app.generation, pending, Ok(()))));
        let started = app.chat.arrival(ChatRow::Outgoing(key));
        assert!(started.is_some());
        assert!(app.chat.shows_pending(key));
        app.chat.accept(key, 5);
        app.insert(
            Line {
                sequence: 5,
                body: "Hello".into(),
                id: "5".into(),
                author_id: "1".into(),
                author: "Mira".into(),
                unix_ms: 0,
                revision: 0,
                reply: None,
                command_result: false,
                attachment: None,
            },
            false,
        );
        assert!(!app.chat.shows_pending(key));
        assert_eq!(app.chat.arrival(ChatRow::Outgoing(key)), None);
        assert_eq!(app.chat.arrival(ChatRow::Posted(5)), started);
        drop(app.update(Message::AckRecorded(app.generation, key, Ok(()))));
        assert!(app.chat.pending.is_empty());
        assert_eq!(app.chat.arrival(ChatRow::Posted(5)), started);
    }

    #[test]
    fn bursts_are_bounded_and_leaving_live_chat_cancels_entries() {
        let mut app = App::new(None);
        app.chat.follows_live = true;
        for sequence in 1..=200 {
            app.chat.arrive(ChatRow::Posted(sequence), Instant::now());
        }
        assert_eq!(app.chat.arrivals.len(), 6);
        assert!(app.chat.arrival(ChatRow::Posted(1)).is_none());
        assert!(app.chat.arrival(ChatRow::Posted(200)).is_some());
        drop(app.update(Message::Scrolled(false)));
        assert!(app.chat.arrivals.is_empty());
        app.chat.arrive(ChatRow::Posted(201), Instant::now());
        drop(app.update(Message::Channel(Uuid::new_v4())));
        assert!(app.chat.arrivals.is_empty());
    }

    #[test]
    fn queueing_in_another_channel_cannot_move_the_current_history() {
        let mut app = App::new(None);
        app.channel = Some(Uuid::new_v4());
        let pending = Pending {
            channel: Uuid::new_v4(),
            key: Uuid::new_v4(),
            body: "Hello".into(),
            reply_to: None,
            failed: false,
        };
        drop(app.update(Message::Queued(app.generation, pending, Ok(()))));
        assert!(app.chat.arrivals.is_empty());
        assert!(!app.chat.follows_live);
        assert_eq!(app.chat.pending.len(), 1);
    }

    #[test]
    fn member_toggle_ignores_stale_completions_and_stops_when_hidden() {
        let mut app = App::new(None);
        app.channel = Some(Uuid::new_v4());
        app.people = Some(true);
        drop(app.update(Message::TogglePeople));
        assert!(app.people_animating && !app.people_visible());
        drop(app.update(Message::TogglePeople));
        drop(app.update(Message::PeopleSettled(false)));
        assert!(app.people_animating && app.people_visible());
        drop(app.update(Message::PeopleSettled(true)));
        assert!(!app.people_animating);
        drop(app.update(Message::TogglePeople));
        drop(app.update(Message::WindowResized(760.)));
        assert!(!app.people_animating && !app.people_visible());
        drop(app.update(Message::WindowResized(1160.)));
        app.prefs.reduce_motion = true;
        drop(app.update(Message::TogglePeople));
        assert!(app.people_visible() && !app.people_animating);
    }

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
