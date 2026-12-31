use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    routing::{get, patch},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use relay_protocol::control::{BANNER_BYTES, MAX_IDENTITY_BODY, PICTURE_BYTES, unpack_loop};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    api::{App, Body, Ids},
    communities::{Community, lock_role},
    domain,
    error::{ApiError, Result},
    identity::{Actor, User, confirm_session},
};

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/me/identity", patch(edit_profile))
        .route("/communities/{community}/identity", patch(edit_community))
        .layer(DefaultBodyLimit::max(MAX_IDENTITY_BODY))
        .layer(axum::middleware::from_fn(limit_uploads))
        .route("/pictures/{picture}", get(read))
        .route("/pictures/{picture}/preview", get(preview))
        .route("/pictures/{picture}/motion", get(motion))
}

async fn limit_uploads(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<axum::response::Response> {
    static UPLOADS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let _permit = UPLOADS.try_acquire().map_err(|_| ApiError::Busy)?;
    Ok(next.run(request).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileEdit {
    username: Option<String>,
    display_name: Option<String>,
    picture: Option<String>,
    banner: Option<String>,
    picture_motion: Option<String>,
    banner_motion: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommunityEdit {
    name: Option<String>,
    description: Option<String>,
    picture: Option<String>,
    banner: Option<String>,
    picture_motion: Option<String>,
    banner_motion: Option<String>,
}

fn optional_text(value: Option<&str>, limit: usize) -> Result<Option<&str>> {
    let trimmed = value.map(str::trim);
    if trimmed.is_some_and(|s| s.chars().count() > limit || s.chars().any(char::is_control)) {
        return Err(ApiError::Invalid("invalid_name"));
    }
    Ok(trimmed)
}

fn pixels(encoded: Option<&str>, length: usize) -> Result<Option<Vec<u8>>> {
    match encoded {
        None | Some("") => Ok(None),
        Some(value) if value.len() > length.div_ceil(3) * 4 => Err(ApiError::Rejected(
            axum::http::StatusCode::PAYLOAD_TOO_LARGE,
            "invalid_picture",
        )),
        Some(value) => STANDARD
            .decode(value)
            .ok()
            .filter(|p| p.len() == length)
            .map(Some)
            .ok_or(ApiError::Invalid("invalid_picture")),
    }
}

async fn clip(value: Option<String>, poster: bool, banner: bool) -> Result<Option<Vec<u8>>> {
    let Some(value) = value else { return Ok(None) };
    if !poster {
        return Err(ApiError::Invalid("invalid_motion"));
    }
    static VALIDATORS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let permit = VALIDATORS.try_acquire().map_err(|_| ApiError::Busy)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let bytes = STANDARD
            .decode(value)
            .map_err(|_| ApiError::Invalid("invalid_motion"))?;
        unpack_loop(&bytes, banner).ok_or(ApiError::Invalid("invalid_motion"))?;
        Ok(Some(bytes))
    })
    .await
    .map_err(|_| ApiError::Internal)?
}

async fn edit_profile(
    State(app): State<App>,
    actor: Actor,
    Body(edit): Body<ProfileEdit>,
) -> Result<Json<User>> {
    let username = edit.username.as_deref().map(domain::username).transpose()?;
    let display = optional_text(edit.display_name.as_deref(), 100)?;
    let picture = pixels(edit.picture.as_deref(), PICTURE_BYTES)?;
    let banner = pixels(edit.banner.as_deref(), BANNER_BYTES)?;
    let square_motion = clip(edit.picture_motion, picture.is_some(), false).await?;
    let wide_motion = clip(edit.banner_motion, banner.is_some(), true).await?;
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT id FROM relay.users WHERE id = $1 FOR NO KEY UPDATE")
        .bind(actor.user_id)
        .execute(&mut *tx)
        .await?;
    confirm_session(&mut tx, actor.user_id, actor.session_id, false).await?;
    let user = sqlx::query_as(
        "UPDATE relay.users SET username = COALESCE($2, username),
           display_name = CASE WHEN $3::text IS NULL THEN display_name ELSE NULLIF($3, '') END,
           picture_id = CASE WHEN NOT $4 THEN picture_id WHEN $5::bytea IS NULL THEN NULL ELSE gen_random_uuid() END,
           banner_id = CASE WHEN NOT $6 THEN banner_id WHEN $7::bytea IS NULL THEN NULL ELSE gen_random_uuid() END,
           banner = CASE WHEN $6 THEN $7 ELSE banner END,
           picture_motion = CASE WHEN $4 THEN $8 ELSE picture_motion END,
           banner_motion = CASE WHEN $6 THEN $9 ELSE banner_motion END,
           picture = CASE WHEN $4 THEN $5 ELSE picture END,
           avatar_url = CASE WHEN $4 THEN NULL ELSE avatar_url END
         WHERE id = $1 RETURNING id, username, display_name, picture_id, banner_id"
    ).bind(actor.user_id).bind(username).bind(display).bind(edit.picture.is_some()).bind(picture)
        .bind(edit.banner.is_some()).bind(banner).bind(square_motion).bind(wide_motion)
        .fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(user))
}

async fn edit_community(
    State(app): State<App>,
    actor: Actor,
    Ids(id): Ids<Uuid>,
    Body(edit): Body<CommunityEdit>,
) -> Result<Json<Community>> {
    let name = edit.name.as_deref().map(domain::name).transpose()?;
    let description = optional_text(edit.description.as_deref(), 160)?;
    let picture = pixels(edit.picture.as_deref(), PICTURE_BYTES)?;
    let banner = pixels(edit.banner.as_deref(), BANNER_BYTES)?;
    let square_motion = clip(edit.picture_motion, picture.is_some(), false).await?;
    let wide_motion = clip(edit.banner_motion, banner.is_some(), true).await?;
    let mut tx = app.pool.begin().await?;
    let role = lock_role(&mut tx, id, actor.user_id).await?;
    role.require_manager()?;
    confirm_session(&mut tx, actor.user_id, actor.session_id, false).await?;
    let community = sqlx::query_as(
        "UPDATE relay.communities SET name = COALESCE($2, name),
           description = CASE WHEN $3::text IS NULL THEN description ELSE NULLIF($3, '') END,
           picture_id = CASE WHEN NOT $4 THEN picture_id WHEN $5::bytea IS NULL THEN NULL ELSE gen_random_uuid() END,
           banner_id = CASE WHEN NOT $6 THEN banner_id WHEN $7::bytea IS NULL THEN NULL ELSE gen_random_uuid() END,
           banner = CASE WHEN $6 THEN $7 ELSE banner END,
           picture_motion = CASE WHEN $4 THEN $8 ELSE picture_motion END,
           banner_motion = CASE WHEN $6 THEN $9 ELSE banner_motion END,
           picture = CASE WHEN $4 THEN $5 ELSE picture END
         WHERE id = $1 RETURNING id, name, description, picture_id, banner_id, is_public, $10::smallint AS role"
    ).bind(id).bind(name).bind(description).bind(edit.picture.is_some()).bind(picture)
        .bind(edit.banner.is_some()).bind(banner).bind(square_motion).bind(wide_motion).bind(role)
        .fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(community))
}

// Select either the poster or the loop. A poster read never detoasts motion data.
async fn asset(app: &App, viewer: Uuid, id: Uuid, motion: bool) -> Result<(String, bool)> {
    let (data, animated): (Option<Vec<u8>>, bool) = sqlx::query_as(
        "SELECT CASE WHEN picture_id = $1 THEN CASE WHEN $3 THEN picture_motion ELSE picture END
                     ELSE CASE WHEN $3 THEN banner_motion ELSE banner END END,
                CASE WHEN picture_id = $1 THEN picture_motion IS NOT NULL ELSE banner_motion IS NOT NULL END
           FROM relay.users u WHERE (picture_id = $1 OR banner_id = $1)
         AND (u.id = $2 OR EXISTS (SELECT 1 FROM relay.memberships viewer
            JOIN relay.memberships owner USING (community_id)
            WHERE viewer.user_id = $2 AND owner.user_id = u.id))
         UNION ALL
         SELECT CASE WHEN picture_id = $1 THEN CASE WHEN $3 THEN picture_motion ELSE picture END
                     ELSE CASE WHEN $3 THEN banner_motion ELSE banner END END,
                CASE WHEN picture_id = $1 THEN picture_motion IS NOT NULL ELSE banner_motion IS NOT NULL END
           FROM relay.communities c WHERE (picture_id = $1 OR banner_id = $1)
         AND (is_public OR EXISTS (SELECT 1 FROM relay.memberships m
            WHERE m.community_id = c.id AND m.user_id = $2))",
    )
    .bind(id).bind(viewer).bind(motion)
    .fetch_optional(&app.pool).await?.ok_or(ApiError::NotFound)?;
    Ok((STANDARD.encode(data.ok_or(ApiError::NotFound)?), animated))
}

async fn read(State(app): State<App>, actor: Actor, Ids(id): Ids<Uuid>) -> Result<Json<String>> {
    Ok(Json(asset(&app, actor.user_id, id, false).await?.0))
}

async fn preview(
    State(app): State<App>,
    actor: Actor,
    Ids(id): Ids<Uuid>,
) -> Result<Json<(String, bool)>> {
    Ok(Json(asset(&app, actor.user_id, id, false).await?))
}

async fn motion(State(app): State<App>, actor: Actor, Ids(id): Ids<Uuid>) -> Result<Json<String>> {
    Ok(Json(asset(&app, actor.user_id, id, true).await?.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_have_one_exact_size_and_text_is_bounded() {
        for size in [1, PICTURE_BYTES - 1, PICTURE_BYTES + 1] {
            assert!(pixels(Some(&STANDARD.encode(vec![1; size])), PICTURE_BYTES).is_err());
        }
        assert!(pixels(Some("invalid!"), PICTURE_BYTES).is_err());
        assert!(pixels(Some(""), PICTURE_BYTES).unwrap().is_none());
        assert_eq!(optional_text(Some("  Sol  "), 3).unwrap(), Some("Sol"));
        assert!(optional_text(Some("a\nb"), 20).is_err());
        assert!(optional_text(Some("abcd"), 3).is_err());
    }
}
