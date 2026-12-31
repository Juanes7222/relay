use std::{net::Ipv4Addr, num::NonZeroU16, sync::Arc};

use iced::Task;
use relay_client_sdk::federation::{
    AccountChange, AccountVerification, Accounts, Attempt, Completion, Directory, PublicProfile,
    SignIn,
};

use super::{App, Control, Error, Instant, Login, Message, Profile, Uuid, describe, vault};

mod loopback;
use loopback::BrowserHandoff;

#[derive(Default)]
pub struct Federation {
    pub directory: Option<Directory>,
    pub loading_directory: bool,
    pub legacy: bool,
    pub accounts: Option<Accounts>,
    pub waiting: Option<Waiting>,
    pub starting: bool,
    pub updating: bool,
    pub password: String,
    pub confirm_unlink: Option<Uuid>,
    pub integration_only: bool,
    pub notice: Option<String>,
    pub peer: Option<(Uuid, Option<PublicProfile>)>,
    run: u64,
}

impl Federation {
    pub fn open_registration(&self) -> bool {
        self.directory
            .as_ref()
            .is_some_and(|directory| directory.open_federated_registration)
    }
}

#[derive(Clone)]
pub struct Waiting {
    api: Control,
    target: Target,
    attempt: Attempt,
    pub title: &'static str,
    pub checking: bool,
    deadline: Instant,
    handoff: Arc<BrowserHandoff>,
}

#[derive(Clone)]
enum Target {
    SignIn {
        voice_origin: String,
        remember: bool,
    },
    Account {
        token: String,
        success: &'static str,
    },
}

impl Target {
    fn token(&self) -> Option<&str> {
        match self {
            Self::Account { token, .. } => Some(token),
            Self::SignIn { .. } => None,
        }
    }
}

enum BrowserRequest {
    SignIn {
        provider: String,
        invitation: Option<String>,
        voice_origin: String,
        remember: bool,
    },
    Account {
        token: String,
        input: AccountVerification,
    },
}

#[derive(Clone)]
pub enum Poll {
    Pending,
    SignedIn(Box<Login>),
    Updated(&'static str),
}

#[derive(Clone)]
pub enum StartError {
    Api(Error),
    Loopback,
    ServerUpdate,
}

impl From<Error> for StartError {
    fn from(error: Error) -> Self {
        Self::Api(error)
    }
}

#[derive(Clone)]
pub enum Event {
    LoadProviders,
    ToggleLegacy,
    Providers(String, Result<Directory, Error>),
    SignIn(String),
    Verify(AccountVerification),
    Started(u64, Result<Box<Waiting>, StartError>),
    OpenBrowser,
    BrowserOpened(u64, bool),
    Poll(u64, Result<Poll, Error>),
    Cancel,
    Accounts(u64, Result<Accounts, Error>),
    Change(AccountChange),
    Changed(u64, Result<(), Error>),
    ConfirmUnlink(Option<Uuid>),
    IntegrationOnly(bool),
    Password(String),
    VerifyPassword,
    SeeProfile(Uuid),
    ProfileLoaded(u64, Uuid, Result<PublicProfile, Error>),
    CloseProfile,
}

fn message(event: Event) -> Message {
    Message::Federated(event)
}

impl App {
    pub(super) fn federated(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::LoadProviders => return self.discover_identity_providers(),
            Event::ToggleLegacy if !self.busy => {
                self.federation.legacy = !self.federation.legacy;
                self.form.password.clear();
                self.error = None;
            }
            Event::Providers(origin, result)
                if self.account.is_none() && self.form.origin == origin =>
            {
                self.federation.loading_directory = false;
                self.federation.directory = match result {
                    Ok(directory) => Some(directory),
                    Err(Error::Rejected { status: 404, .. }) => Some(Directory {
                        providers: Vec::new(),
                        legacy_registration: true,
                        open_federated_registration: false,
                    }),
                    Err(error) => {
                        self.error = Some(describe(error));
                        None
                    }
                };
            }
            Event::SignIn(provider) => return self.federated_sign_in(provider),
            Event::Verify(input) => return self.federated_account(input),
            Event::Started(run, result) if run == self.federation.run => {
                self.federation.starting = false;
                match result {
                    Ok(waiting) => {
                        self.federation.waiting = Some(*waiting);
                        return self.open_identity_browser();
                    }
                    Err(StartError::Api(error)) => {
                        self.busy = false;
                        self.identity_failure(error);
                    }
                    Err(StartError::Loopback) => {
                        self.busy = false;
                        self.error = Some(
                            "Relay could not start browser authorization on this device. Try again."
                                .into(),
                        );
                    }
                    Err(StartError::ServerUpdate) => {
                        self.busy = false;
                        self.error = Some("This server needs an update to support automatic browser authorization.".into());
                    }
                }
            }
            Event::Started(_, Ok(waiting)) => return cancel_attempt(*waiting),
            Event::OpenBrowser => return self.open_identity_browser(),
            Event::BrowserOpened(run, false) if run == self.federation.run => {
                self.error = Some("Relay could not open the browser. Try opening it again.".into());
            }
            Event::Cancel => return self.cancel_identity_attempt(),
            Event::Poll(run, result) if run == self.federation.run => {
                if let Some(waiting) = &mut self.federation.waiting {
                    waiting.checking = false;
                }
                match result {
                    Ok(Poll::Pending) => self.federation.notice = None,
                    Err(Error::Network) => {
                        self.federation.notice = Some("The server is unreachable. Relay will retry until this attempt expires.".into());
                    }
                    Ok(Poll::SignedIn(login)) => {
                        self.federation.waiting = None;
                        return self.update(Message::Authenticated(Ok(login)));
                    }
                    Ok(Poll::Updated(success)) => {
                        self.federation.waiting = None;
                        self.error = None;
                        self.federation.notice = Some(success.into());
                        return self.load_external_accounts();
                    }
                    Err(error) => {
                        self.federation.waiting = None;
                        self.federation.notice = None;
                        self.busy = false;
                        if error.unauthorized() && self.account.is_some() {
                            return self.expired();
                        }
                        self.identity_failure(error);
                    }
                }
            }
            Event::Accounts(generation, result) if generation == self.generation => match result {
                Ok(accounts) => {
                    if let Some(account) = self.account.as_mut() {
                        account
                            .profile
                            .user
                            .display_name
                            .clone_from(&accounts.profile.display_name);
                    }
                    self.federation.accounts = Some(accounts);
                }
                Err(Error::Rejected { status: 404, .. }) => self.federation.accounts = None,
                Err(error) if error.unauthorized() => return self.expired(),
                Err(error) => self.error = Some(identity_error(error)),
            },
            Event::Change(change) => {
                self.federation.confirm_unlink = None;
                return self.change_external_account(change);
            }
            Event::Changed(generation, result) if generation == self.generation => {
                self.federation.updating = false;
                match result {
                    Ok(()) => {
                        self.error = None;
                        return self.load_external_accounts();
                    }
                    Err(error) if error.unauthorized() => return self.expired(),
                    Err(error) => self.identity_failure(error),
                }
            }
            Event::ConfirmUnlink(id) => self.federation.confirm_unlink = id,
            Event::IntegrationOnly(value) => self.federation.integration_only = value,
            Event::Password(password) if password.len() <= 1024 => {
                self.federation.password = password
            }
            Event::VerifyPassword => return self.verify_legacy_password(),
            Event::SeeProfile(user) => return self.load_peer_profile(user),
            Event::ProfileLoaded(generation, user, result)
                if generation == self.generation
                    && self
                        .federation
                        .peer
                        .as_ref()
                        .is_some_and(|(id, _)| *id == user) =>
            {
                match result {
                    Ok(profile) => {
                        self.federation.peer = Some((user, Some(profile)));
                        return self.fetch_pictures();
                    }
                    Err(error) if error.unauthorized() => return self.expired(),
                    Err(error) => {
                        self.federation.peer = None;
                        self.identity_failure(error);
                    }
                }
            }
            Event::CloseProfile => self.federation.peer = None,
            _ => {}
        }
        Task::none()
    }

    fn identity_failure(&mut self, error: Error) {
        if self.account.is_none()
            && matches!(&error, Error::Rejected { code, .. } if code == "invitation_required")
        {
            self.form.register = true;
        }
        if matches!(&error, Error::Rejected { code, .. } if code == "verification_required")
            && let Some(accounts) = &mut self.federation.accounts
        {
            accounts.recently_verified = false;
        }
        self.error = Some(identity_error(error));
    }

    fn load_peer_profile(&mut self, user: Uuid) -> Task<Message> {
        let Some(account) = self.account.as_ref().filter(|account| account.verified) else {
            return Task::none();
        };
        let api = account.api.clone();
        let token = account.secret.clone();
        let generation = self.generation;
        self.federation.peer = Some((user, None));
        Task::perform(
            async move { api.user_profile(&token, user).await },
            move |result| message(Event::ProfileLoaded(generation, user, result)),
        )
    }

    pub(super) fn discover_identity_providers(&mut self) -> Task<Message> {
        if self.busy || self.federation.loading_directory {
            return Task::none();
        }
        let origin = self.form.origin.clone();
        let api = match Control::new(&origin) {
            Ok(api) => api,
            Err(error) => {
                self.error = Some(describe(error));
                return Task::none();
            }
        };
        self.federation.loading_directory = true;
        self.error = None;
        Task::perform(
            async move { api.identity_providers().await },
            move |result| message(Event::Providers(origin, result)),
        )
    }

    fn federated_sign_in(&mut self, provider: String) -> Task<Message> {
        if self.busy || self.initializing || self.store.is_none() || self.account.is_some() {
            return Task::none();
        }
        let Some((api, voice_origin)) = self.login_endpoints() else {
            return Task::none();
        };
        let invitation = if self.form.register && !self.federation.open_registration() {
            let invitation = self.form.invite.trim();
            if invitation.is_empty() {
                self.error = Some("Enter your invitation code.".into());
                return Task::none();
            }
            Some(invitation.to_owned())
        } else {
            None
        };
        let request = BrowserRequest::SignIn {
            provider,
            invitation,
            voice_origin,
            remember: self.form.remember && vault::AVAILABLE,
        };
        self.busy = true;
        self.start_browser_attempt(api, request)
    }

    fn federated_account(&mut self, input: AccountVerification) -> Task<Message> {
        if self.federation.starting || self.federation.waiting.is_some() || self.federation.updating
        {
            return Task::none();
        }
        let Some(account) = self.account.as_ref().filter(|account| account.verified) else {
            return Task::none();
        };
        self.start_browser_attempt(
            account.api.clone(),
            BrowserRequest::Account {
                token: account.secret.clone(),
                input,
            },
        )
    }

    fn start_browser_attempt(&mut self, api: Control, request: BrowserRequest) -> Task<Message> {
        self.federation.run += 1;
        self.federation.notice = None;
        self.federation.starting = true;
        self.error = None;
        let run = self.federation.run;
        Task::perform(
            async move { Waiting::start(api, request).await.map(Box::new) },
            move |result| message(Event::Started(run, result)),
        )
    }

    fn open_identity_browser(&self) -> Task<Message> {
        let Some(waiting) = &self.federation.waiting else {
            return Task::none();
        };
        let run = self.federation.run;
        let url = waiting.attempt.browser_url.to_string();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || webbrowser::open(&url).is_ok())
                    .await
                    .unwrap_or(false)
            },
            move |opened| message(Event::BrowserOpened(run, opened)),
        )
    }

    pub(super) fn poll_identity_attempt(&mut self) -> Task<Message> {
        let Some(waiting) = &mut self.federation.waiting else {
            return Task::none();
        };
        if waiting.checking {
            return Task::none();
        }
        if Instant::now() >= waiting.deadline {
            let cancel = self.cancel_identity_attempt();
            self.error = Some("The browser attempt expired. Start again in Relay.".into());
            return cancel;
        }
        waiting.checking = true;
        let waiting = waiting.clone();
        let run = self.federation.run;
        Task::perform(
            async move {
                let receipt = waiting.handoff.receipt();
                let completion = waiting
                    .api
                    .complete_browser_federation(
                        &waiting.attempt,
                        waiting.target.token(),
                        receipt.as_deref(),
                    )
                    .await?;
                match (completion, waiting.target) {
                    (Completion::Pending, _) => Ok(Poll::Pending),
                    (Completion::Updated, Target::Account { success, .. }) => {
                        Ok(Poll::Updated(success))
                    }
                    (
                        Completion::SignedIn { login },
                        Target::SignIn {
                            voice_origin,
                            remember,
                        },
                    ) => Ok(Poll::SignedIn(Box::new(Login {
                        profile: Profile {
                            origin: waiting.api.origin().into(),
                            voice_origin,
                            setup: super::ProfileSetup::provisional_username(&login.user.username)
                                .then_some(super::ProfileSetup::ChooseUsername),
                            user: login.user,
                            session: login.session,
                        },
                        secret: login.token,
                        remember,
                    }))),
                    _ => Err(Error::Response),
                }
            },
            move |result| message(Event::Poll(run, result)),
        )
    }

    pub(super) fn cancel_identity_attempt(&mut self) -> Task<Message> {
        self.federation.run += 1;
        self.federation.starting = false;
        self.federation.notice = None;
        if self.account.is_none() {
            self.busy = false;
        }
        self.federation
            .waiting
            .take()
            .map_or_else(Task::none, cancel_attempt)
    }

    pub(super) fn load_external_accounts(&self) -> Task<Message> {
        let Some(account) = self.account.as_ref().filter(|account| account.verified) else {
            return Task::none();
        };
        let api = account.api.clone();
        let token = account.secret.clone();
        let generation = self.generation;
        Task::perform(
            async move { api.external_accounts(&token).await },
            move |result| message(Event::Accounts(generation, result)),
        )
    }

    fn change_external_account(&mut self, change: AccountChange) -> Task<Message> {
        let Some((api, token, generation)) = self.begin_account_change() else {
            return Task::none();
        };
        Task::perform(
            async move { api.change_external_account(&token, change).await },
            move |result| message(Event::Changed(generation, result)),
        )
    }

    fn verify_legacy_password(&mut self) -> Task<Message> {
        if self.federation.password.is_empty() {
            return Task::none();
        }
        let Some((api, token, generation)) = self.begin_account_change() else {
            return Task::none();
        };
        let password = std::mem::take(&mut self.federation.password);
        Task::perform(
            async move { api.verify_password(&token, password).await },
            move |result| message(Event::Changed(generation, result)),
        )
    }

    fn begin_account_change(&mut self) -> Option<(Control, String, u64)> {
        let account = self.account.as_ref().filter(|account| account.verified)?;
        if self.federation.updating || self.federation.starting || self.federation.waiting.is_some()
        {
            return None;
        }
        self.federation.updating = true;
        self.error = None;
        self.federation.notice = None;
        Some((account.api.clone(), account.secret.clone(), self.generation))
    }
}

impl Waiting {
    async fn start(api: Control, request: BrowserRequest) -> Result<Self, StartError> {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|_| StartError::Loopback)?;
        let address = listener.local_addr().map_err(|_| StartError::Loopback)?;
        let loopback_port = NonZeroU16::new(address.port()).ok_or(StartError::Loopback)?;
        let loopback_key = Uuid::new_v4();
        let (attempt, target, title) = match request {
            BrowserRequest::SignIn {
                provider,
                invitation,
                voice_origin,
                remember,
            } => {
                let attempt = api
                    .start_sign_in(SignIn::Continue {
                        provider,
                        invitation,
                        loopback_port,
                        loopback_key,
                    })
                    .await
                    .map_err(|error| match &error {
                        Error::Rejected { code, .. } if code == "invalid_json" => {
                            StartError::ServerUpdate
                        }
                        _ => error.into(),
                    })?;
                (
                    attempt,
                    Target::SignIn {
                        voice_origin,
                        remember,
                    },
                    "Continue in your browser",
                )
            }
            BrowserRequest::Account { token, input } => {
                let importing = matches!(&input, AccountVerification::Profile { .. });
                let (title, success) = match &input {
                    AccountVerification::Link { .. } => {
                        ("Connect an external account", "External account connected.")
                    }
                    AccountVerification::Verify { .. } => (
                        "Verify your Relay account",
                        "Account verification completed.",
                    ),
                    AccountVerification::Profile { .. } => {
                        ("Import an external profile", "External profile imported.")
                    }
                };
                let attempt = api
                    .start_browser_account_verification(&token, input, loopback_port, loopback_key)
                    .await
                    .map_err(|error| match error {
                        Error::Rejected { status: 404, .. } if !importing => {
                            StartError::ServerUpdate
                        }
                        _ => error.into(),
                    })?;
                (attempt, Target::Account { token, success }, title)
            }
        };
        let handoff = BrowserHandoff::serve(listener, address, loopback_key, api.origin());
        Ok(Self {
            api,
            target,
            attempt,
            title,
            checking: false,
            deadline: Instant::now() + super::Duration::from_secs(300),
            handoff: Arc::new(handoff),
        })
    }
}

fn cancel_attempt(waiting: Waiting) -> Task<Message> {
    Task::future(async move {
        let _ = waiting
            .api
            .cancel_federation(&waiting.attempt, waiting.target.token())
            .await;
    })
    .discard()
}

fn identity_error(error: Error) -> String {
    let Error::Rejected { code, .. } = &error else {
        return describe(error);
    };
    match code.as_str() {
        "external_identity_in_use" => "This external account already belongs to a Relay account.",
        "external_identity_unlinked" => "This external account is not linked to the expected Relay account.",
        "external_sign_in_disabled" => "Sign-in is disabled for this external account.",
        "external_account_limit" => "This Relay account has reached its connected account limit.",
        "last_authentication_method" => "Keep at least one usable sign-in method. Connect or enable another account first.",
        "verification_required" => "Verify your account before changing sign-in methods.",
        "password_rejected" => "The password was rejected.",
        "provider_unavailable" => "This provider is disabled or could not be reached. Try again or choose another provider.",
        "authorization_denied" => "Authorization was canceled or denied in the browser.",
        "invitation_required" => "This server requires an invitation to create a Relay account.",
        "authentication_attempt_ended" => "This browser attempt ended. Start again in Relay.",
        "invalid_provider_response" | "provider_response_replayed" => "Relay could not verify the provider response. Start again.",
        "external_profile_identity_mismatch" => "Sign in to the connected external account to import its profile.",
        "profile_fields_unavailable" => "The external provider did not supply that profile field.",
        "provider_profile_unavailable" => "The provider did not supply an external profile to import.",
        "already_exists" => "That Relay username already exists.",
        _ => return describe(error),
    }.into()
}
