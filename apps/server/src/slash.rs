use axum::{
    Json, Router,
    extract::State,
    http::{Method, StatusCode},
    routing::{get, put},
};
use rand::RngExt;
use relay_protocol::{
    control::{
        MAX_SLASH_ARGUMENT_BYTES, ManagedSlashCommand, SlashArgument, SlashCommand, SlashSettings,
        valid_slash_name,
    },
    v1::MAX_TEXT_BYTES,
};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::{
    api::{App, Body, Ids},
    communities::lock_role,
    domain::{ChannelKind, Role},
    error::{ApiError, Result},
    identity::Actor,
};

const MAX_CUSTOM_COMMANDS: i64 = 32;
const BUILT_INS: [(&str, &str, SlashArgument); 3] = [
    ("me", "Describe an action", SlashArgument::Text),
    (
        "roll",
        "Roll a die with 2–1000 sides (default 6)",
        SlashArgument::Sides,
    ),
    ("shrug", "Post a shrug", SlashArgument::None),
];

#[derive(sqlx::FromRow)]
struct Config {
    name: String,
    description: String,
    response: Option<String>,
    minimum_role: Role,
    channel_id: Option<Uuid>,
    enabled: bool,
}

impl Config {
    fn available(&self, channel: Uuid, role: Role) -> bool {
        self.enabled && self.minimum_role <= role && self.channel_id.is_none_or(|id| id == channel)
    }

    fn argument(&self) -> SlashArgument {
        if let Some((_, _, argument)) = built_in(&self.name) {
            argument
        } else if self
            .response
            .as_ref()
            .is_some_and(|response| response.contains("{text}"))
        {
            SlashArgument::Text
        } else {
            SlashArgument::None
        }
    }

    fn managed(self, customized: bool) -> ManagedSlashCommand<Role> {
        ManagedSlashCommand {
            built_in: built_in(&self.name).is_some(),
            name: self.name,
            customized,
            settings: SlashSettings {
                description: self.description,
                response: self.response,
                minimum_role: self.minimum_role,
                channel_id: self.channel_id,
                enabled: self.enabled,
            },
        }
    }
}

fn built_in(name: &str) -> Option<(&'static str, &'static str, SlashArgument)> {
    BUILT_INS.into_iter().find(|(id, _, _)| *id == name)
}

fn default_config((name, description, _): (&str, &str, SlashArgument)) -> Config {
    Config {
        name: name.into(),
        description: description.into(),
        response: None,
        minimum_role: Role::Member,
        channel_id: None,
        enabled: true,
    }
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/communities/{community}/commands", get(manage))
        .route(
            "/communities/{community}/commands/{name}",
            put(save).post(save).delete(remove),
        )
        .route(
            "/communities/{community}/channels/{channel}/commands",
            get(catalog),
        )
}

async fn configured(
    connection: &mut PgConnection,
    community: Uuid,
    name: &str,
) -> Result<Option<Config>> {
    Ok(sqlx::query_as(
        "SELECT name, description, response, minimum_role, channel_id, enabled
         FROM relay.slash_commands WHERE community_id = $1 AND name = $2",
    )
    .bind(community)
    .bind(name)
    .fetch_optional(connection)
    .await?)
}

async fn configurations(
    connection: &mut PgConnection,
    community: Uuid,
) -> Result<Vec<(Config, bool)>> {
    let stored: Vec<Config> = sqlx::query_as(
        "SELECT name, description, response, minimum_role, channel_id, enabled
         FROM relay.slash_commands WHERE community_id = $1",
    )
    .bind(community)
    .fetch_all(connection)
    .await?;
    let mut entries: Vec<_> = stored.into_iter().map(|config| (config, true)).collect();
    for entry in BUILT_INS {
        if !entries.iter().any(|(config, _)| config.name == entry.0) {
            entries.push((default_config(entry), false));
        }
    }
    entries.sort_unstable_by(|(left, _), (right, _)| left.name.cmp(&right.name));
    Ok(entries)
}

async fn manage(
    State(app): State<App>,
    actor: Actor,
    Ids(community): Ids<Uuid>,
) -> Result<Json<Vec<ManagedSlashCommand<Role>>>> {
    let mut tx = app.pool.begin().await?;
    let role = lock_role(&mut tx, community, actor.user_id).await?;
    role.require_manager()?;
    let entries = configurations(&mut tx, community).await?;
    tx.commit().await?;
    Ok(Json(
        entries
            .into_iter()
            .filter(|(config, _)| config.minimum_role <= role)
            .map(|(config, customized)| config.managed(customized))
            .collect(),
    ))
}

async fn catalog(
    State(app): State<App>,
    actor: Actor,
    Ids((community, channel)): Ids<(Uuid, Uuid)>,
) -> Result<Json<Vec<SlashCommand>>> {
    let mut tx = app.pool.begin().await?;
    let role = lock_role(&mut tx, community, actor.user_id).await?;
    check_channel(&mut tx, community, channel, role).await?;
    let entries = configurations(&mut tx, community).await?;
    tx.commit().await?;
    Ok(Json(
        entries
            .into_iter()
            .filter_map(|(config, _)| {
                config.available(channel, role).then(|| SlashCommand {
                    argument: config.argument(),
                    name: config.name,
                    description: config.description,
                })
            })
            .collect(),
    ))
}

async fn check_channel(
    connection: &mut PgConnection,
    community: Uuid,
    channel: Uuid,
    role: Role,
) -> Result<()> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM relay.channels WHERE community_id = $1 AND id = $2 AND kind = $3 AND minimum_role <= $4",
    )
    .bind(community)
    .bind(channel)
    .bind(ChannelKind::Text)
    .bind(role)
    .fetch_optional(connection)
    .await?
    .ok_or(ApiError::NotFound)?;
    Ok(())
}

async fn save(
    State(app): State<App>,
    method: Method,
    actor: Actor,
    Ids((community, name)): Ids<(Uuid, String)>,
    Body(input): Body<SlashSettings<Role>>,
) -> Result<(StatusCode, Json<ManagedSlashCommand<Role>>)> {
    validate_name(&name)?;
    let native = built_in(&name).is_some();
    let description = input.description.trim();
    if description.is_empty()
        || description.len() > 160
        || description.chars().any(char::is_control)
    {
        return Err(ApiError::Invalid("invalid_command_description"));
    }
    let response = input.response.as_deref().map(str::trim);
    match response {
        Some(response) if !native && valid_text(response, 2048) => {}
        None if native => {}
        _ => return Err(ApiError::Invalid("invalid_command_response")),
    }

    let mut tx = app.pool.begin().await?;
    let role = lock_role(&mut tx, community, actor.user_id).await?;
    role.require_manager()?;
    let existing = configured(&mut tx, community, &name).await?;
    if role < input.minimum_role
        || existing
            .as_ref()
            .is_some_and(|entry| role < entry.minimum_role)
    {
        return Err(ApiError::Forbidden);
    }
    if method == Method::POST && (native || existing.is_some()) {
        return Err(ApiError::Conflict("already_exists"));
    }
    if method == Method::PUT && !native && existing.is_none() {
        return Err(ApiError::NotFound);
    }
    if let Some(channel) = input.channel_id {
        // Existing scopes can still be edited after their channel is deleted.
        if existing.as_ref().and_then(|entry| entry.channel_id) != Some(channel) {
            check_channel(&mut tx, community, channel, role).await?;
        }
    }
    if !native && existing.is_none() {
        let built_in_names: Vec<_> = BUILT_INS.iter().map(|(name, _, _)| *name).collect();
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM relay.slash_commands WHERE community_id = $1 AND NOT (name = ANY($2))",
        )
        .bind(community)
        .bind(built_in_names)
        .fetch_one(&mut *tx)
        .await?;
        if count >= MAX_CUSTOM_COMMANDS {
            return Err(ApiError::Conflict("command_limit_reached"));
        }
    }
    let saved: Config = sqlx::query_as(
        "INSERT INTO relay.slash_commands (community_id, name, description, response, minimum_role, channel_id, enabled)
         VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (community_id, name) DO UPDATE
         SET description = excluded.description, response = excluded.response, minimum_role = excluded.minimum_role,
             channel_id = excluded.channel_id, enabled = excluded.enabled
         RETURNING name, description, response, minimum_role, channel_id, enabled",
    )
    .bind(community)
    .bind(name)
    .bind(description)
    .bind(response)
    .bind(input.minimum_role)
    .bind(input.channel_id)
    .bind(input.enabled)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    let status = if method == Method::POST {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(saved.managed(true))))
}

async fn remove(
    State(app): State<App>,
    actor: Actor,
    Ids((community, name)): Ids<(Uuid, String)>,
) -> Result<StatusCode> {
    validate_name(&name)?;
    let mut tx = app.pool.begin().await?;
    let role = lock_role(&mut tx, community, actor.user_id).await?;
    role.require_manager()?;
    if configured(&mut tx, community, &name)
        .await?
        .is_some_and(|entry| role < entry.minimum_role)
    {
        return Err(ApiError::Forbidden);
    }
    sqlx::query("DELETE FROM relay.slash_commands WHERE community_id = $1 AND name = $2")
        .bind(community)
        .bind(name)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) fn validate_name(name: &str) -> Result<()> {
    if valid_slash_name(name) {
        Ok(())
    } else {
        Err(ApiError::Invalid("invalid_command_name"))
    }
}

pub(crate) fn validate_argument(argument: &str) -> Result<()> {
    if argument.is_empty() || valid_text(argument, MAX_SLASH_ARGUMENT_BYTES) {
        Ok(())
    } else {
        Err(ApiError::Invalid("invalid_command_argument"))
    }
}

fn valid_text(text: &str, max_bytes: usize) -> bool {
    text.len() <= max_bytes
        && !text.trim().is_empty()
        && !text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
}

pub(crate) async fn render(
    connection: &mut PgConnection,
    community: Uuid,
    channel: Uuid,
    role: Role,
    user: Uuid,
    name: &str,
    argument: &str,
) -> Result<String> {
    let config = configured(connection, community, name)
        .await?
        .or_else(|| built_in(name).map(default_config))
        .filter(|config| config.available(channel, role))
        .ok_or(ApiError::Invalid("command_unavailable"))?;
    let argument = argument.trim();
    let invalid = ApiError::Invalid("invalid_command_argument");
    match config.argument() {
        SlashArgument::None if !argument.is_empty() => return Err(invalid),
        SlashArgument::Text if argument.is_empty() => return Err(invalid),
        _ => {}
    }
    if name == "roll" {
        let sides = parse_sides(argument)?;
        let rolled = rand::rng().random_range(1..=sides);
        return Ok(format!("🎲 Rolled {rolled} (d{sides})"));
    }
    if name == "shrug" {
        return Ok("¯\\_(ツ)_/¯".into());
    }
    let template = if name == "me" {
        "{user} {text}"
    } else {
        config.response.as_deref().ok_or(ApiError::Internal)?
    };
    let username = if template.contains("{user}") {
        sqlx::query_scalar::<_, String>("SELECT username FROM relay.users WHERE id = $1")
            .bind(user)
            .fetch_one(connection)
            .await?
    } else {
        String::new()
    };
    render_template(template, &username, argument)
}

fn parse_sides(argument: &str) -> Result<u16> {
    if argument.is_empty() {
        return Ok(6);
    }
    argument
        .parse()
        .ok()
        .filter(|sides| (2..=1000).contains(sides))
        .ok_or(ApiError::Invalid("invalid_command_sides"))
}

fn render_template(mut rest: &str, username: &str, argument: &str) -> Result<String> {
    let mut output = String::new();
    while let Some(start) = rest.find('{') {
        output.push_str(&rest[..start]);
        rest = &rest[start..];
        if let Some(after) = rest.strip_prefix("{user}") {
            output.push_str(username);
            rest = after;
        } else if let Some(after) = rest.strip_prefix("{text}") {
            output.push_str(argument);
            rest = after;
        } else {
            output.push('{');
            rest = &rest[1..];
        }
        if output.len() > MAX_TEXT_BYTES {
            return Err(ApiError::Invalid("command_result_too_large"));
        }
    }
    output.push_str(rest);
    if !valid_text(&output, MAX_TEXT_BYTES) {
        return Err(ApiError::Invalid("command_result_too_large"));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substitutions_do_not_interpret_user_input() {
        assert_eq!(
            render_template("{user}: {text} {unknown}", "alice", "{user}").unwrap(),
            "alice: {user} {unknown}"
        );
    }

    #[test]
    fn refuses_oversized_template_expansion() {
        assert!(matches!(
            render_template("{text}{text}{text}{text}{text}", "alice", &"a".repeat(1024)),
            Err(ApiError::Invalid("command_result_too_large"))
        ));
    }

    #[test]
    fn validates_roll_bounds() {
        assert_eq!(parse_sides("").unwrap(), 6);
        assert_eq!(parse_sides("1000").unwrap(), 1000);
        assert!(parse_sides("1").is_err());
        assert!(parse_sides("1001").is_err());
        assert!(parse_sides("2 3").is_err());
    }
}
