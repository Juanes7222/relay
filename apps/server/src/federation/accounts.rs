use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{delete, get, put},
};
use serde::{Deserialize, Serialize};
use sqlx::{Acquire, PgConnection, PgPool};
use uuid::Uuid;

use crate::{
    api::{App, Body, Ids},
    error::{ApiError, Result},
    identity::{Actor, confirm_session, start_session},
    invitations,
};

use super::{Completed, Completion, ProviderSummary, Verified, summaries};

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/me/external-accounts", get(list))
        .route(
            "/me/external-accounts/{account}",
            put(update).delete(unlink),
        )
        .route(
            "/me/external-accounts/{account}/profile",
            put(apply_profile),
        )
        .route("/me/profile", delete(clear_profile))
        .route("/users/{user}/profile", get(public_profile))
}

const MAX_ACCOUNTS: i64 = 24;

#[derive(sqlx::FromRow)]
pub(super) struct External {
    id: Uuid,
    pub(super) authority: String,
    sign_in_enabled: bool,
    visible: bool,
    profile_imported: bool,
    profile_name: Option<String>,
    profile_avatar: Option<String>,
    profile_url: Option<String>,
}

#[derive(Serialize)]
struct Account {
    id: Uuid,
    provider: Option<String>,
    label: String,
    sign_in_enabled: bool,
    visible: bool,
    profile_imported: bool,
    profile: ExternalProfile,
}

#[derive(Serialize)]
struct ExternalProfile {
    name: Option<String>,
    avatar_url: Option<String>,
    url: Option<String>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Profile {
    display_name: Option<String>,
    avatar_url: Option<String>,
}

#[derive(Serialize)]
struct Accounts {
    accounts: Vec<Account>,
    providers: Vec<ProviderSummary>,
    has_password: bool,
    recently_verified: bool,
    profile: Profile,
}

#[derive(Serialize)]
struct PublicAccount {
    label: String,
    profile: ExternalProfile,
}

#[derive(Serialize)]
struct PublicProfile {
    id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    picture_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    banner_id: Option<Uuid>,
    username: String,
    #[serde(flatten)]
    profile: Profile,
    accounts: Vec<PublicAccount>,
}

pub(super) async fn lock_user(connection: &mut PgConnection, user: Uuid) -> Result<bool> {
    sqlx::query_scalar(
        "SELECT password_hash IS NOT NULL FROM relay.users WHERE id = $1 FOR NO KEY UPDATE",
    )
    .bind(user)
    .fetch_optional(connection)
    .await?
    .ok_or(ApiError::Unauthorized)
}

pub(super) async fn owned(pool: &PgPool, user: Uuid, id: Uuid) -> Result<External> {
    sqlx::query_as(
        "SELECT id, authority, sign_in_enabled, visible, profile_imported, profile_name,
        profile_avatar, profile_url FROM relay.external_accounts WHERE user_id = $1 AND id = $2",
    )
    .bind(user)
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or(ApiError::NotFound)
}

pub(super) async fn login(
    connection: &mut PgConnection,
    authority: &str,
    subject: &str,
) -> Result<(Completed, Uuid)> {
    let user = sqlx::query_scalar(
        "SELECT user_id FROM relay.external_accounts WHERE authority = $1 AND subject = $2",
    )
    .bind(authority)
    .bind(subject)
    .fetch_optional(&mut *connection)
    .await?
    .ok_or(ApiError::Invalid("external_identity_unlinked"))?;
    lock_user(connection, user).await?;
    verify_link(connection, user, authority, subject).await?;
    let login = start_session(connection, user).await?;
    Ok((Completed::SignedIn { login }, user))
}

pub(super) async fn register(
    connection: &mut PgConnection,
    attempt: Completion,
    subject: &str,
) -> Result<(Completed, Uuid)> {
    let username = attempt.username.ok_or(ApiError::Internal)?;
    let digest: Option<[u8; 32]> = attempt
        .invitation_hash
        .map(TryInto::try_into)
        .transpose()
        .map_err(|_| ApiError::Internal)?;
    let associated: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM relay.external_accounts WHERE authority = $1 AND subject = $2)",
    ).bind(&attempt.authority).bind(subject).fetch_one(&mut *connection).await?;
    if associated {
        return Err(ApiError::Conflict("external_identity_in_use"));
    }
    let user = sqlx::query_scalar("INSERT INTO relay.users (username) VALUES ($1) RETURNING id")
        .bind(&username)
        .fetch_one(&mut *connection)
        .await?;
    link(connection, user, &attempt.authority, subject, true).await?;
    if let Some(digest) = digest
        && let Some(community) = invitations::redeem(connection, &digest, user, false).await?
    {
        invitations::add_member(connection, community, user).await?;
    }
    let login = start_session(connection, user).await?;
    Ok((Completed::SignedIn { login }, user))
}

pub(super) async fn sign_in_or_register(
    connection: &mut PgConnection,
    mut attempt: Completion,
    subject: &str,
    open_registration: bool,
) -> Result<(Completed, Uuid)> {
    match login(connection, &attempt.authority, subject).await {
        Err(ApiError::Invalid("external_identity_unlinked")) => {}
        result => return result,
    }
    if !open_registration && attempt.invitation_hash.is_none() {
        return Err(ApiError::Invalid("invitation_required"));
    }
    attempt.username = Some(format!(
        "relay_{}",
        &Uuid::new_v4().simple().to_string()[..24]
    ));
    let authority = attempt.authority.clone();
    let mut registration = connection.begin().await?;
    match register(&mut registration, attempt, subject).await {
        Err(ApiError::Conflict("external_identity_in_use")) => {
            // Another attempt registered the same verified identity while this one was in flight.
            registration.rollback().await?;
            login(connection, &authority, subject).await
        }
        result => {
            if result.is_ok() {
                registration.commit().await?;
            } else {
                registration.rollback().await?;
            }
            result
        }
    }
}

pub(super) async fn link(
    connection: &mut PgConnection,
    user: Uuid,
    authority: &str,
    subject: &str,
    enabled: bool,
) -> Result<()> {
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM relay.external_accounts WHERE authority = $1 AND subject = $2",
    )
    .bind(authority)
    .bind(subject)
    .fetch_optional(&mut *connection)
    .await?;
    if let Some(existing) = existing {
        return if existing == user {
            Ok(())
        } else {
            Err(ApiError::Conflict("external_identity_in_use"))
        };
    }
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM relay.external_accounts WHERE user_id = $1")
            .bind(user)
            .fetch_one(&mut *connection)
            .await?;
    if count >= MAX_ACCOUNTS {
        return Err(ApiError::Conflict("external_account_limit"));
    }
    let inserted = sqlx::query(
        "INSERT INTO relay.external_accounts (user_id, authority, subject, sign_in_enabled) VALUES ($1, $2, $3, $4)
         ON CONFLICT (authority, subject) DO NOTHING",
    ).bind(user).bind(authority).bind(subject).bind(enabled).execute(connection).await?;
    if inserted.rows_affected() == 0 {
        return Err(ApiError::Conflict("external_identity_in_use"));
    }
    Ok(())
}

pub(super) async fn verify_link(
    connection: &mut PgConnection,
    user: Uuid,
    authority: &str,
    subject: &str,
) -> Result<()> {
    let enabled: Option<bool> = sqlx::query_scalar(
        "SELECT sign_in_enabled FROM relay.external_accounts WHERE user_id = $1 AND authority = $2 AND subject = $3",
    ).bind(user).bind(authority).bind(subject).fetch_optional(connection).await?;
    match enabled {
        Some(true) => Ok(()),
        Some(false) => Err(ApiError::Conflict("external_sign_in_disabled")),
        None => Err(ApiError::Invalid("external_identity_unlinked")),
    }
}

pub(super) async fn import_profile(
    connection: &mut PgConnection,
    user: Uuid,
    authority: &str,
    account: Option<Uuid>,
    verified: Verified,
) -> Result<()> {
    let changed = sqlx::query(
        "UPDATE relay.external_accounts SET profile_imported = true, profile_name = $5,
            profile_avatar = $6, profile_url = $7
         WHERE id = $1 AND user_id = $2 AND authority = $3 AND subject = $4",
    )
    .bind(account)
    .bind(user)
    .bind(authority)
    .bind(verified.subject)
    .bind(verified.name)
    .bind(verified.avatar)
    .bind(verified.url)
    .execute(connection)
    .await?;
    if changed.rows_affected() == 0 {
        return Err(ApiError::Conflict("external_profile_identity_mismatch"));
    }
    Ok(())
}

fn presentation(app: &App, authority: &str) -> (Option<String>, String) {
    if let Some((id, provider)) = app
        .federation
        .iter()
        .flat_map(|f| &f.providers)
        .find(|(_, provider)| provider.authority() == authority)
    {
        return (Some(id.clone()), provider.label.clone());
    }
    let label = match authority {
        "https://discord.com" => "Discord",
        "https://accounts.google.com" => "Google",
        "https://steamcommunity.com/openid" => "Steam",
        _ => "OpenID Connect",
    };
    (None, label.into())
}

impl External {
    fn profile(&self) -> ExternalProfile {
        ExternalProfile {
            name: self.profile_name.clone(),
            avatar_url: self.profile_avatar.clone(),
            url: self.profile_url.clone(),
        }
    }
}

async fn list(State(app): State<App>, actor: Actor) -> Result<Json<Accounts>> {
    let accounts: Vec<External> = sqlx::query_as(
        "SELECT id, authority, sign_in_enabled, visible, profile_imported, profile_name, profile_avatar, profile_url
         FROM relay.external_accounts WHERE user_id = $1 ORDER BY id",
    ).bind(actor.user_id).fetch_all(&app.pool).await?;
    let accounts = accounts
        .into_iter()
        .map(|account| {
            let (provider, label) = presentation(&app, &account.authority);
            Account {
                id: account.id,
                provider,
                label,
                sign_in_enabled: account.sign_in_enabled,
                visible: account.visible,
                profile_imported: account.profile_imported,
                profile: account.profile(),
            }
        })
        .collect();
    let (has_password, display_name, avatar_url, recently_verified) = sqlx::query_as(
        "SELECT u.password_hash IS NOT NULL, u.display_name, u.avatar_url,
         COALESCE(s.identity_verified_at > now() - interval '5 minutes', false)
         FROM relay.users u JOIN relay.sessions s ON s.user_id = u.id
         WHERE u.id = $1 AND s.id = $2 AND s.expires_at > now()",
    )
    .bind(actor.user_id)
    .bind(actor.session_id)
    .fetch_optional(&app.pool)
    .await?
    .ok_or(ApiError::Unauthorized)?;
    Ok(Json(Accounts {
        accounts,
        providers: summaries(&app),
        has_password,
        recently_verified,
        profile: Profile {
            display_name,
            avatar_url,
        },
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    visible: Option<bool>,
    sign_in_enabled: Option<bool>,
    #[serde(default)]
    clear_profile: bool,
}

async fn update(
    State(app): State<App>,
    actor: Actor,
    Ids(id): Ids<Uuid>,
    Body(input): Body<Update>,
) -> Result<StatusCode> {
    let mut tx = app.pool.begin().await?;
    let has_password = lock_user(&mut tx, actor.user_id).await?;
    confirm_session(
        &mut tx,
        actor.user_id,
        actor.session_id,
        input.sign_in_enabled.is_some(),
    )
    .await?;
    let (authority, currently_enabled): (String, bool) = sqlx::query_as(
        "SELECT authority, sign_in_enabled FROM relay.external_accounts WHERE id = $1 AND user_id = $2",
    ).bind(id).bind(actor.user_id).fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound)?;
    if input.sign_in_enabled == Some(false) && currently_enabled && !has_password {
        require_alternative(&app, &mut tx, actor.user_id, id).await?;
    }
    if input.sign_in_enabled == Some(true)
        && !app
            .federation
            .iter()
            .flat_map(|f| f.providers.values())
            .any(|provider| provider.authority() == authority)
    {
        return Err(super::provider_unavailable());
    }
    sqlx::query(
        "UPDATE relay.external_accounts SET visible = COALESCE($3, visible),
         sign_in_enabled = COALESCE($4, sign_in_enabled), profile_imported = profile_imported AND NOT $5,
         profile_name = CASE WHEN $5 THEN NULL ELSE profile_name END,
         profile_avatar = CASE WHEN $5 THEN NULL ELSE profile_avatar END,
         profile_url = CASE WHEN $5 THEN NULL ELSE profile_url END
         WHERE id = $1 AND user_id = $2",
    ).bind(id).bind(actor.user_id).bind(input.visible).bind(input.sign_in_enabled).bind(input.clear_profile)
    .execute(&mut *tx).await?;
    tx.commit().await?;
    tracing::info!(user = %actor.user_id, external_account = %id, "external account settings updated");
    Ok(StatusCode::NO_CONTENT)
}

async fn require_alternative(
    app: &App,
    connection: &mut PgConnection,
    user: Uuid,
    excluded: Uuid,
) -> Result<()> {
    let configured: Vec<&str> = app
        .federation
        .iter()
        .flat_map(|f| f.providers.values())
        .map(super::Provider::authority)
        .collect();
    let available: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM relay.external_accounts WHERE user_id = $1 AND id <> $2
           AND sign_in_enabled AND authority = ANY($3))",
    )
    .bind(user)
    .bind(excluded)
    .bind(&configured)
    .fetch_one(connection)
    .await?;
    if !available {
        return Err(ApiError::Conflict("last_authentication_method"));
    }
    Ok(())
}

async fn unlink(State(app): State<App>, actor: Actor, Ids(id): Ids<Uuid>) -> Result<StatusCode> {
    let mut tx = app.pool.begin().await?;
    let has_password = lock_user(&mut tx, actor.user_id).await?;
    confirm_session(&mut tx, actor.user_id, actor.session_id, true).await?;
    let enabled: bool = sqlx::query_scalar(
        "SELECT sign_in_enabled FROM relay.external_accounts WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(actor.user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    if enabled && !has_password {
        require_alternative(&app, &mut tx, actor.user_id, id).await?;
    }
    sqlx::query("DELETE FROM relay.external_accounts WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(actor.user_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    tracing::info!(user = %actor.user_id, external_account = %id, "external account disconnected");
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyProfile {
    #[serde(default)]
    display_name: bool,
    #[serde(default)]
    avatar: bool,
}

async fn apply_profile(
    State(app): State<App>,
    actor: Actor,
    Ids(id): Ids<Uuid>,
    Body(input): Body<ApplyProfile>,
) -> Result<StatusCode> {
    if !input.display_name && !input.avatar {
        return Err(ApiError::Invalid("select_profile_fields"));
    }
    let mut tx = app.pool.begin().await?;
    lock_user(&mut tx, actor.user_id).await?;
    confirm_session(&mut tx, actor.user_id, actor.session_id, false).await?;
    let changed = sqlx::query(
        "UPDATE relay.users u SET display_name = CASE WHEN $3 THEN a.profile_name ELSE u.display_name END,
            avatar_url = CASE WHEN $4 THEN a.profile_avatar ELSE u.avatar_url END
         FROM relay.external_accounts a WHERE u.id = $1 AND a.user_id = u.id AND a.id = $2
           AND a.profile_imported AND (NOT $3 OR a.profile_name IS NOT NULL)
           AND (NOT $4 OR a.profile_avatar IS NOT NULL)",
    ).bind(actor.user_id).bind(id).bind(input.display_name).bind(input.avatar).execute(&mut *tx).await?;
    if changed.rows_affected() == 0 {
        return Err(ApiError::Invalid("profile_fields_unavailable"));
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn clear_profile(State(app): State<App>, actor: Actor) -> Result<StatusCode> {
    let mut tx = app.pool.begin().await?;
    lock_user(&mut tx, actor.user_id).await?;
    confirm_session(&mut tx, actor.user_id, actor.session_id, false).await?;
    sqlx::query("UPDATE relay.users SET display_name = NULL, avatar_url = NULL WHERE id = $1")
        .bind(actor.user_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn public_profile(
    State(app): State<App>,
    actor: Actor,
    Ids(user): Ids<Uuid>,
) -> Result<Json<PublicProfile>> {
    let (username, display_name, avatar_url, picture_id, banner_id) = sqlx::query_as(
        "SELECT u.username, u.display_name, u.avatar_url, u.picture_id, u.banner_id FROM relay.users u WHERE u.id = $1
           AND (u.id = $2 OR EXISTS (SELECT 1 FROM relay.memberships viewer
               JOIN relay.memberships owner ON owner.community_id = viewer.community_id
               WHERE viewer.user_id = $2 AND owner.user_id = u.id))",
    )
    .bind(user)
    .bind(actor.user_id)
    .fetch_optional(&app.pool)
    .await?
    .ok_or(ApiError::NotFound)?;
    let visible: Vec<External> = sqlx::query_as(
        "SELECT id, authority, sign_in_enabled, visible, profile_imported, profile_name, profile_avatar, profile_url
         FROM relay.external_accounts WHERE visible AND user_id = $1
           AND (user_id = $2 OR EXISTS (SELECT 1 FROM relay.memberships viewer
               JOIN relay.memberships owner ON owner.community_id = viewer.community_id
               WHERE viewer.user_id = $2 AND owner.user_id = $1)) ORDER BY id",
    ).bind(user).bind(actor.user_id).fetch_all(&app.pool).await?;
    let accounts = visible
        .into_iter()
        .map(|account| PublicAccount {
            label: presentation(&app, &account.authority).1,
            profile: account.profile(),
        })
        .collect();
    Ok(Json(PublicProfile {
        id: user,
        picture_id,
        banner_id,
        username,
        profile: Profile {
            display_name,
            avatar_url,
        },
        accounts,
    }))
}
