//! JSON contracts shared by the v1 control API and media clients.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_CHAT_ATTACHMENT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_CHAT_FILENAME_BYTES: usize = 180;
pub const CHAT_ATTACHMENT_DIGEST: &str = "x-relay-content-sha256";

pub fn chat_attachment_digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    const HEX: &[u8] = b"0123456789abcdef";
    Sha256::digest(bytes)
        .iter()
        .flat_map(|&byte| {
            [
                char::from(HEX[usize::from(byte >> 4)]),
                char::from(HEX[usize::from(byte & 15)]),
            ]
        })
        .collect()
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DirectThread {
    pub id: Uuid,
    pub community_id: Uuid,
    pub peer_id: Uuid,
    pub username: String,
}

pub const MAX_ACTIVITY_CHANNELS: usize = 64;
pub const ACTIVITY_COUNT_LIMIT: u32 = 100;
pub const MAX_TEXT_SEARCH_BYTES: usize = 256;
pub const MAX_TEXT_REVISIONS: usize = 160;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TextSearch {
    pub query: String,
    pub author: Option<String>,
    pub before: Option<u64>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TextEdit {
    pub text: String,
    pub revision: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TextPage {
    pub messages: Vec<crate::v1::TextMessage>,
    pub next_before: Option<u64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TextActivityRequest {
    pub channel_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_through: Option<u64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct TextActivity {
    pub channel_id: Uuid,
    pub head: u64,
    pub read_through: u64,
    pub unread: u32,
    pub mentions: u32,
    pub latest_unread: u64,
    pub latest_mention: u64,
}

/// Identity thumbnails are tightly packed, row-major RGBA8 pixels.
pub const PICTURE_SIDE: u32 = 128;
/// Decoded length of a single identity thumbnail.
pub const PICTURE_BYTES: usize = (PICTURE_SIDE * PICTURE_SIDE * 4) as usize;

pub const BANNER_WIDTH: u32 = 540;
pub const BANNER_HEIGHT: u32 = 180;
pub const BANNER_BYTES: usize = (BANNER_WIDTH * BANNER_HEIGHT * 4) as usize;
pub const LOOP_FRAMES: usize = 30;
pub const FRAME_MS: u32 = 100;
pub const AVATAR_FRAME: (u32, u32) = (96, 96);
pub const BANNER_FRAME: (u32, u32) = (240, 80);
pub const MAX_IDENTITY_BODY: usize = 6 * 1024 * 1024;

/// Allow for the zlib envelope and worst-case expansion of incompressible input.
pub const fn loop_limit(banner: bool) -> usize {
    let (w, h) = if banner { BANNER_FRAME } else { AVATAR_FRAME };
    (w * h * 4) as usize * LOOP_FRAMES + 16384
}

/// A single bounded zlib stream. Reject truncation, trailing bytes, partial frames
/// and output larger than the advertised loop budget before creating image handles.
pub fn unpack_loop(bytes: &[u8], banner: bool) -> Option<Vec<u8>> {
    use flate2::{Decompress, FlushDecompress, Status};
    if bytes.len() > loop_limit(banner) {
        return None;
    }
    let (width, height) = if banner { BANNER_FRAME } else { AVATAR_FRAME };
    let stride = (width * height * 4) as usize;
    let mut data = vec![0; stride * LOOP_FRAMES + 1];
    let mut decoder = Decompress::new(true);
    let status = decoder
        .decompress(bytes, &mut data, FlushDecompress::Finish)
        .ok()?;
    let length = decoder.total_out() as usize;
    if status != Status::StreamEnd
        || decoder.total_in() != bytes.len() as u64
        || !length.is_multiple_of(stride)
        || !(2..=LOOP_FRAMES).contains(&(length / stride))
    {
        return None;
    }
    data.truncate(length);
    Some(data)
}

pub const MAX_SLASH_ARGUMENT_BYTES: usize = 1024;

pub fn valid_slash_name(name: &str) -> bool {
    name.len() <= 32
        && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SlashArgument {
    None,
    Text,
    Sides,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
    pub argument: SlashArgument,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SlashSettings<R> {
    pub description: String,
    pub response: Option<String>,
    pub minimum_role: R,
    pub channel_id: Option<Uuid>,
    pub enabled: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ManagedSlashCommand<R> {
    pub name: String,
    pub built_in: bool,
    pub customized: bool,
    pub settings: SlashSettings<R>,
}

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
