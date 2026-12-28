use anyhow::{Result, ensure};
use bytes::Bytes;
use prost::Message;
use relay_protocol::v1::{Envelope, PROTOCOL_MAJOR, envelope::Payload};

pub const MAX_SIGNAL_BYTES: usize = 64 * 1024;
pub const RESUME_HEADER: &str = "relay-voice-resume";
pub const ROSTER_HEADER: &str = "relay-voice-roster";
pub const VIDEO_HEADER: &str = "relay-video";

pub fn encode(id: String, payload: Payload) -> Bytes {
    Bytes::from(
        Envelope {
            protocol_major: PROTOCOL_MAJOR,
            message_id: id,
            cursor: None,
            payload: Some(payload),
        }
        .encode_to_vec(),
    )
}

pub fn decode(data: Bytes) -> Result<Envelope> {
    ensure!(
        data.len() <= MAX_SIGNAL_BYTES,
        "voice signal exceeds the size limit"
    );
    let envelope = Envelope::decode(data)?;
    ensure!(
        envelope.protocol_major == PROTOCOL_MAJOR,
        "unsupported voice protocol version"
    );
    ensure!(
        envelope.message_id.len() <= 64,
        "voice signal identifier exceeds the size limit"
    );
    Ok(envelope)
}
