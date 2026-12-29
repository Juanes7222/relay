use std::sync::LazyLock;

use iced::widget::{column, image};
use relay_client_sdk::federation::{
    AccountChange, AccountVerification, ExternalAccount, PublicProfile,
};

use crate::model::federation::{Event, Waiting};

use super::*;

fn action(event: Event) -> Message {
    Message::Federated(event)
}

pub(super) fn peer_profile(app: &App, profile: Option<&PublicProfile>) -> View<'static> {
    let title = profile.map_or("Loading profile…", |profile| {
        profile
            .profile
            .display_name
            .as_deref()
            .unwrap_or(&profile.username)
    });
    let mut content = column![
        profile
            .and_then(|user| user.banner_id)
            .map(|id| container(identity::banner(app, Some(id), true))
                .height(150)
                .max_width(450)
                .width(Fill)),
        row![
            profile.map(|user| identity::peer(app, user.id, user.picture_id)),
            heading(title, 16).width(Fill),
            command("Close", action(Event::CloseProfile)),
        ]
        .align_y(Alignment::Center)
    ]
    .spacing(8);
    if let Some(profile) = profile {
        if profile.profile.display_name.is_some() {
            content = content.push(quiet(format!("@{}", profile.username)));
        }
        for account in &profile.accounts {
            let mut line = row![text(account.label.clone()).size(14)];
            if let Some(name) = &account.profile.name {
                line = line.push(quiet(name));
            }
            if let Some(url) = &account.profile.url {
                line = line.push(command("Copy profile link", Message::Copy(url.clone())));
            }
            content = content.push(line.spacing(8).align_y(Alignment::Center));
        }
    }
    container(
        scrollable(content)
            .height(Length::Shrink)
            .direction(vertical_scroll()),
    )
    .max_height(300)
    .padding([8, 20])
    .width(Fill)
    .into()
}

fn provider_icon(label: &str) -> View<'static> {
    static DISCORD: LazyLock<image::Handle> = LazyLock::new(|| {
        image::Handle::from_bytes(include_bytes!("../../assets/discord.png").as_slice())
    });
    static GOOGLE: LazyLock<image::Handle> = LazyLock::new(|| {
        image::Handle::from_bytes(include_bytes!("../../assets/google.png").as_slice())
    });
    static STEAM: LazyLock<image::Handle> = LazyLock::new(|| {
        image::Handle::from_bytes(include_bytes!("../../assets/steam.png").as_slice())
    });
    let handle = match label {
        "Discord" => &*DISCORD,
        "Google" => &*GOOGLE,
        "Steam" => &*STEAM,
        _ => return icon(GLOBE).size(19).width(22).height(20).into(),
    };
    image(handle.clone()).width(22).height(20).into()
}

pub(super) fn sign_in_options(app: &App) -> View<'_> {
    let mut options = column![].spacing(12);
    if let Some(directory) = &app.federation.directory {
        for provider in &directory.providers {
            options = options.push(art::with_arrow(
                button(
                    container(
                        row![
                            provider_icon(&provider.label),
                            text(format!("Continue with {}", provider.label))
                                .size(15)
                                .font(MEDIUM),
                        ]
                        .spacing(11)
                        .align_y(Alignment::Center),
                    )
                    .center_x(Fill),
                )
                .style(provider_button)
                .padding([14, 38])
                .width(Fill)
                .on_press_maybe((!app.busy).then(|| action(Event::SignIn(provider.id.clone())))),
                !app.busy && app.motion_enabled(),
            ));
        }
        if directory.providers.is_empty() {
            options = options.push(quiet("This server has no external sign-in providers."));
        }
    } else {
        let load =
            (!app.federation.loading_directory && !app.busy).then(|| action(Event::LoadProviders));
        options = options.push(
            primary(
                if app.federation.loading_directory {
                    "Checking server…"
                } else {
                    "Load sign-in options"
                },
                load,
            )
            .width(Fill)
            .padding(14),
        );
    }
    options.into()
}

pub(super) fn browser_attempt(waiting: &Waiting, notice: Option<&str>) -> View<'static> {
    let mut content = column![heading(waiting.title, 16)].spacing(8);
    if waiting.attempt.pairing_code.is_empty() {
        content = content.push(quiet(
            "Authorize the request there to sign in here automatically.",
        ));
    } else {
        content = content
            .push(quiet("Enter this pairing code on the Relay page opened in your browser, then return here."))
            .push(
                row![
                    text(waiting.attempt.pairing_code.clone()).size(20).font(BOLD),
                    command("Copy code", Message::Copy(waiting.attempt.pairing_code.clone())),
                ]
                .spacing(9)
                .align_y(Alignment::Center),
            );
    }
    content = content.push(
        row![
            command("Open browser", action(Event::OpenBrowser)),
            command("Cancel", action(Event::Cancel))
                .on_press_maybe((!waiting.checking).then(|| action(Event::Cancel))),
        ]
        .spacing(7),
    );
    if let Some(notice) = notice {
        content = content.push(quiet(notice));
    }
    content.into()
}

pub(super) fn connected_accounts(app: &App) -> View<'static> {
    let federation = &app.federation;
    let mut content = column![heading("Connected accounts", 18)].spacing(12);
    if let Some(waiting) = &federation.waiting {
        content = content.push(browser_attempt(waiting, federation.notice.as_deref()));
    } else if federation.starting {
        content = content.push(quiet("Preparing browser verification…"));
    } else if let Some(notice) = &federation.notice {
        content = content.push(quiet(notice));
    }
    let Some(accounts) = &federation.accounts else {
        return content
            .push(quiet("Connected accounts are unavailable."))
            .into();
    };
    let idle = app.account.as_ref().is_some_and(|account| account.verified)
        && !federation.starting
        && federation.waiting.is_none()
        && !federation.updating;

    if !accounts.recently_verified {
        let mut verify =
            column![heading("Verify your account to change sign-in methods", 15),].spacing(6);
        for provider in &accounts.providers {
            if accounts.accounts.iter().any(|account| {
                account.provider.as_deref() == Some(&provider.id) && account.sign_in_enabled
            }) {
                verify = verify.push(primary(
                    format!("Verify with {}", provider.label),
                    idle.then(|| {
                        action(Event::Verify(AccountVerification::Verify {
                            provider: provider.id.clone(),
                        }))
                    }),
                ));
            }
        }
        if accounts.has_password {
            verify = verify.push(
                row![
                    field("Current Relay password", &federation.password)
                        .secure(true)
                        .on_input(|password| action(Event::Password(password)))
                        .on_submit(action(Event::VerifyPassword)),
                    primary(
                        "Verify password",
                        (idle && !federation.password.is_empty())
                            .then(|| action(Event::VerifyPassword))
                    ),
                ]
                .spacing(8),
            );
        }
        content = content.push(verify);
    }
    for account in &accounts.accounts {
        content = content.push(divider()).push(account_row(
            account,
            idle,
            accounts.recently_verified,
            federation.confirm_unlink,
        ));
    }

    if !accounts.providers.is_empty() {
        content = content
            .push(divider())
            .push(heading("Connect another account", 15))
            .push(
                checkbox(federation.integration_only)
                    .label("Connect for profile integration only")
                    .on_toggle(|value| action(Event::IntegrationOnly(value))),
            );
        for provider in &accounts.providers {
            content = content.push(primary(
                format!("Connect {}", provider.label),
                (idle && accounts.recently_verified).then(|| {
                    action(Event::Verify(AccountVerification::Link {
                        provider: provider.id.clone(),
                        sign_in_enabled: !federation.integration_only,
                    }))
                }),
            ));
        }
    }

    let mut profile = column![heading("Connected profile details", 15)].spacing(6);
    if let Some(name) = &accounts.profile.display_name {
        profile = profile.push(text(name.clone()));
    }
    if accounts.profile.avatar_url.is_some() {
        profile = profile.push(quiet("An imported avatar is set."));
    }
    if accounts.profile.display_name.is_some() || accounts.profile.avatar_url.is_some() {
        profile = profile.push(primary(
            "Clear display name and imported avatar",
            idle.then(|| action(Event::Change(AccountChange::ClearRelayProfile))),
        ));
    } else {
        profile = profile.push(quiet(
            "Import a connected profile, then select fields to use in Relay.",
        ));
    }
    content.push(divider()).push(profile).into()
}

fn account_row(
    account: &ExternalAccount,
    idle: bool,
    verified: bool,
    confirm: Option<uuid::Uuid>,
) -> View<'static> {
    let id = account.id;
    let available = account.provider.is_some();
    let mut content = column![
        row![
            heading(&account.label, 15).width(Fill),
            quiet(if available {
                "Connected"
            } else {
                "Provider unavailable"
            })
        ]
        .spacing(8),
        checkbox(account.sign_in_enabled)
            .label("Allow sign-in")
            .on_toggle_maybe(
                (idle && verified && (available || account.sign_in_enabled)).then_some(
                    move |enabled| action(Event::Change(AccountChange::SignIn(id, enabled)))
                )
            ),
        checkbox(account.visible)
            .label("Show to people in shared communities")
            .on_toggle_maybe(idle.then_some(move |visible| action(Event::Change(
                AccountChange::Visibility(id, visible)
            )))),
    ]
    .spacing(7);
    if account.profile_imported {
        if let Some(name) = &account.profile.name {
            content = content.push(
                row![
                    text(name.clone()).width(Fill),
                    primary(
                        "Use as Relay display name",
                        idle.then(|| action(Event::Change(AccountChange::ApplyName(id))))
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        if account.profile.avatar_url.is_some() {
            content = content.push(primary(
                "Use as Relay avatar",
                idle.then(|| action(Event::Change(AccountChange::ApplyAvatar(id)))),
            ));
        }
        if let Some(url) = &account.profile.url {
            content = content.push(command(
                "Copy external profile link",
                Message::Copy(url.clone()),
            ));
        }
        content = content.push(primary(
            "Clear imported external profile",
            idle.then(|| action(Event::Change(AccountChange::ClearExternalProfile(id)))),
        ));
    }
    content = content.push(primary(
        if account.profile_imported {
            "Refresh external profile"
        } else {
            "Import external profile"
        },
        (idle && available)
            .then(|| action(Event::Verify(AccountVerification::Profile { account: id }))),
    ));
    if confirm == Some(id) {
        content = content.push(
            row![
                primary(
                    "Confirm disconnect",
                    (idle && verified).then(|| action(Event::Change(AccountChange::Unlink(id))))
                )
                .style(paint(Tone::Danger)),
                command("Cancel", action(Event::ConfirmUnlink(None))),
            ]
            .spacing(8),
        );
    } else {
        content = content.push(primary(
            "Disconnect",
            (idle && verified).then(|| action(Event::ConfirmUnlink(Some(id)))),
        ));
    }
    content.into()
}
