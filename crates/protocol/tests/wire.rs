use prost::Message;
use relay_protocol::v1::{ClientHello, Envelope, PROTOCOL_MAJOR, envelope::Payload};

#[test]
fn client_hello_preserves_the_v1_wire_format() {
    let hello = Envelope {
        protocol_major: PROTOCOL_MAJOR,
        message_id: "ready".into(),
        cursor: None,
        payload: Some(Payload::ClientHello(ClientHello {
            supported_protocol_majors: vec![PROTOCOL_MAJOR],
        })),
    };
    let wire = b"\x08\x01\x12\x05ready\x52\x03\x0a\x01\x01";

    assert_eq!(hello.encode_to_vec(), wire);
    assert_eq!(Envelope::decode(wire.as_slice()).unwrap(), hello);
}

#[test]
fn unknown_payload_fields_leave_envelope_metadata_available() {
    let wire = b"\x08\x01\x12\x05ready\xa2\x06\x00";

    let envelope = Envelope::decode(wire.as_slice()).unwrap();
    assert_eq!(envelope.protocol_major, PROTOCOL_MAJOR);
    assert_eq!(envelope.message_id, "ready");
    assert!(envelope.payload.is_none());
}

#[test]
fn truncated_frames_fail_to_decode() {
    let wire = b"\x12\x05rea";

    assert!(Envelope::decode(wire.as_slice()).is_err());
}
