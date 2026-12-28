//! JSON contracts shared by the v1 control API and media clients.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The room identifier is the voice channel ID. Present the token as a bearer credential.
#[derive(Deserialize, Serialize)]
pub struct VoiceGrant {
    pub room_id: Uuid,
    pub token: String,
    pub expires_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<VoiceTurnCredentials>,
}

/// Temporary credentials for the configured TURN relay.
#[derive(Deserialize, Serialize)]
pub struct VoiceTurnCredentials {
    pub url: String,
    pub username: String,
    pub credential: String,
    pub expires_at: i64,
}

/// A media node asks the control plane to validate a grant for the requested room.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceGrantCheck {
    pub room_id: Uuid,
    pub token: String,
}

/// The control plane derives this identity from a valid, room-scoped grant.
#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct VoiceAuthorization {
    pub user_id: Uuid,
    pub session_id: Uuid,
    pub room_id: Uuid,
    pub expires_at: i64,
}
