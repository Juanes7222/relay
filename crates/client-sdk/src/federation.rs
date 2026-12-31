//! Browser-based identity and external account management for the Relay control API.

use std::num::NonZeroU16;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;
use uuid::Uuid;

use crate::control::{Control, Error, Login, Method};

#[derive(Clone, Deserialize)]
pub struct Provider {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Deserialize)]
pub struct Directory {
    pub providers: Vec<Provider>,
    pub legacy_registration: bool,
    #[serde(default)]
    pub open_federated_registration: bool,
}

#[derive(Clone, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum SignIn {
    Login {
        provider: String,
    },
    Register {
        provider: String,
        username: String,
        #[serde(skip_serializing_if = "String::is_empty")]
        invitation: String,
    },
    Continue {
        provider: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        invitation: Option<String>,
        loopback_port: NonZeroU16,
        loopback_key: Uuid,
    },
}

#[derive(Clone, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum AccountVerification {
    Link {
        provider: String,
        sign_in_enabled: bool,
    },
    Verify {
        provider: String,
    },
    Profile {
        account: Uuid,
    },
}

#[derive(Clone, Deserialize)]
pub struct Attempt {
    pub id: Uuid,
    pub browser_url: Url,
    #[serde(default)]
    pub pairing_code: String,
    proof: String,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Completion {
    Pending,
    SignedIn { login: Login },
    Updated,
}

#[derive(Clone, Deserialize)]
pub struct Accounts {
    pub accounts: Vec<ExternalAccount>,
    pub providers: Vec<Provider>,
    pub has_password: bool,
    pub recently_verified: bool,
    pub profile: Profile,
}

#[derive(Clone, Deserialize)]
pub struct ExternalAccount {
    pub id: Uuid,
    pub provider: Option<String>,
    pub label: String,
    pub sign_in_enabled: bool,
    pub visible: bool,
    pub profile_imported: bool,
    pub profile: ExternalProfile,
}

#[derive(Clone, Deserialize)]
pub struct Profile {
    pub display_name: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Clone, Deserialize)]
pub struct ExternalProfile {
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    pub url: Option<String>,
}

#[derive(Clone, Deserialize)]
pub struct PublicProfile {
    pub picture_id: Option<Uuid>,
    pub banner_id: Option<Uuid>,
    pub id: Uuid,
    pub username: String,
    #[serde(flatten)]
    pub profile: Profile,
    pub accounts: Vec<PublicAccount>,
}

#[derive(Clone, Deserialize)]
pub struct PublicAccount {
    pub label: String,
    pub profile: ExternalProfile,
}

#[derive(Clone)]
pub enum AccountChange {
    Visibility(Uuid, bool),
    SignIn(Uuid, bool),
    ClearExternalProfile(Uuid),
    ApplyName(Uuid),
    ApplyAvatar(Uuid),
    Unlink(Uuid),
    ClearRelayProfile,
}

fn valid_browser_token(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

impl Control {
    pub async fn identity_providers(&self) -> Result<Directory, Error> {
        self.send(Method::GET, "auth/providers", None, None).await
    }

    pub async fn start_sign_in(&self, input: SignIn) -> Result<Attempt, Error> {
        let automatic = matches!(&input, SignIn::Continue { .. });
        let attempt = self
            .start_federation("auth/federation", None, input)
            .await?;
        if automatic != attempt.pairing_code.is_empty() {
            return Err(Error::Response);
        }
        Ok(attempt)
    }

    pub async fn start_account_verification(
        &self,
        token: &str,
        input: AccountVerification,
    ) -> Result<Attempt, Error> {
        self.start_federation("me/federation", Some(token), input)
            .await
    }

    pub async fn start_browser_account_verification(
        &self,
        token: &str,
        request: AccountVerification,
        loopback_port: NonZeroU16,
        loopback_key: Uuid,
    ) -> Result<Attempt, Error> {
        let attempt = self
            .start_federation(
                "me/federation/browser",
                Some(token),
                json!({
                    "request": request,
                    "loopback_port": loopback_port,
                    "loopback_key": loopback_key,
                }),
            )
            .await?;
        if !attempt.pairing_code.is_empty() {
            return Err(Error::Response);
        }
        Ok(attempt)
    }

    async fn start_federation(
        &self,
        route: &str,
        token: Option<&str>,
        input: impl Serialize,
    ) -> Result<Attempt, Error> {
        let body = serde_json::to_value(input).map_err(|_| Error::Response)?;
        let attempt: Attempt = self.send(Method::POST, route, token, Some(body)).await?;
        let base = Url::parse(self.origin()).map_err(|_| Error::Origin)?;
        let mut expected = base
            .join(&format!("/api/v1/auth/federation/{}/browser", attempt.id))
            .map_err(|_| Error::Origin)?;
        let valid_code = match attempt.browser_url.fragment() {
            Some(fragment) => {
                expected.set_fragment(Some(fragment));
                attempt.pairing_code.is_empty() && valid_browser_token(fragment, 43)
            }
            None => valid_browser_token(&attempt.pairing_code, 12),
        };
        if attempt.browser_url != expected || !valid_code {
            return Err(Error::Response);
        }
        Ok(attempt)
    }

    pub async fn complete_federation(
        &self,
        attempt: &Attempt,
        token: Option<&str>,
    ) -> Result<Completion, Error> {
        self.submit_federation(attempt, token, "complete", None)
            .await
    }

    pub async fn complete_browser_sign_in(
        &self,
        attempt: &Attempt,
        receipt: Option<&str>,
    ) -> Result<Completion, Error> {
        self.complete_browser_federation(attempt, None, receipt)
            .await
    }

    pub async fn complete_browser_federation(
        &self,
        attempt: &Attempt,
        token: Option<&str>,
        receipt: Option<&str>,
    ) -> Result<Completion, Error> {
        self.submit_federation(attempt, token, "complete", receipt)
            .await
    }

    pub async fn cancel_federation(
        &self,
        attempt: &Attempt,
        token: Option<&str>,
    ) -> Result<(), Error> {
        self.submit_federation(attempt, token, "cancel", None).await
    }

    async fn submit_federation<T: serde::de::DeserializeOwned>(
        &self,
        attempt: &Attempt,
        token: Option<&str>,
        operation: &str,
        receipt: Option<&str>,
    ) -> Result<T, Error> {
        let proof = receipt.map_or_else(
            || json!({"proof": attempt.proof}),
            |receipt| json!({"proof": attempt.proof, "receipt": receipt}),
        );
        self.send(
            Method::POST,
            &format!("auth/federation/{}/{operation}", attempt.id),
            token,
            Some(proof),
        )
        .await
    }

    pub async fn external_accounts(&self, token: &str) -> Result<Accounts, Error> {
        self.send(Method::GET, "me/external-accounts", Some(token), None)
            .await
    }

    pub async fn user_profile(&self, token: &str, user: Uuid) -> Result<PublicProfile, Error> {
        self.send(
            Method::GET,
            &format!("users/{user}/profile"),
            Some(token),
            None,
        )
        .await
    }

    pub async fn verify_password(&self, token: &str, password: String) -> Result<(), Error> {
        self.send(
            Method::POST,
            "auth/password/verify",
            Some(token),
            Some(json!({"password": password})),
        )
        .await
    }

    pub async fn change_external_account(
        &self,
        token: &str,
        change: AccountChange,
    ) -> Result<(), Error> {
        let (id, method, suffix, body): (Uuid, Method, &str, Option<Value>) = match change {
            AccountChange::Visibility(id, visible) => {
                (id, Method::PUT, "", Some(json!({"visible": visible})))
            }
            AccountChange::SignIn(id, enabled) => (
                id,
                Method::PUT,
                "",
                Some(json!({"sign_in_enabled": enabled})),
            ),
            AccountChange::ClearExternalProfile(id) => {
                (id, Method::PUT, "", Some(json!({"clear_profile": true})))
            }
            AccountChange::ApplyName(id) => (
                id,
                Method::PUT,
                "/profile",
                Some(json!({"display_name": true})),
            ),
            AccountChange::ApplyAvatar(id) => {
                (id, Method::PUT, "/profile", Some(json!({"avatar": true})))
            }
            AccountChange::Unlink(id) => (id, Method::DELETE, "", None),
            AccountChange::ClearRelayProfile => {
                return self
                    .send(Method::DELETE, "me/profile", Some(token), None)
                    .await;
            }
        };
        self.send(
            method,
            &format!("me/external-accounts/{id}{suffix}"),
            Some(token),
            body,
        )
        .await
    }
}
