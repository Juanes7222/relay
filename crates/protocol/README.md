# Relay interactive protocol

`proto/relay/v1/` defines the shared v1 wire types. Prost generates Rust into Cargo's build output. The schema and compatibility checks can run locally using Buf and Git.

Each binary WebSocket message is one protobuf `Envelope`. The envelope carries the major version, a message or correlation identifier, an optional stream cursor, and a typed payload. A single WebSocket message already provides framing, so use Prost's ordinary encoding.

The initial hello messages carry the supported and selected major versions. The transport implementation will define when negotiation runs, how requests correlate, and how incompatible peers are rejected. A decoded envelope with no known payload can represent a future variant. Consumers should handle it according to the negotiated protocol and the operation's role.

- Add fields with fresh numbers. Reserve the names and numbers of retired fields.
- Keep the type, cardinality, and meaning of existing fields stable within a major version.
- Add a new package for an incompatible major version. Keep supported earlier packages available during migration.
- Run Buf formatting, linting, and breaking checks. Keep wire fixtures for compatibility-sensitive messages.

Signaling belongs in this protocol. Media packets travel on the WebRTC transport.

## Voice room indicators

An account client requesting the voice roster may send a `VoiceAudioState` envelope only after receiving a `VoiceRoster` with `supports_audio_state` set. The two flags replace the sender's previous state. The media server derives the user and room from the admitted connection, drops the state on departure, and includes active indicators in each complete roster snapshot. Absence from `audio_states` clears any prior icons for that user. Local volume, capture devices, and push-to-talk activity stay private.

Older binary clients read `user_ids` and ignore the new fields. New clients keep sending no audio state to older servers. Update the media service and participating clients to enable remote indicators. No stored data changes.

## Direct-call signaling

`GET /api/v1/communities/{community}/channels/{channel}/direct-call` upgrades to a binary WebSocket using the account bearer credential. The usual `ClientHello` and `ServerHello` run first. Once two authorized users have joined, the control server sends `DirectCallPeer` with both identities and designates exactly one offerer. That client sends `VoiceOffer` with message ID `direct`. The second client returns `VoiceAnswer` with the same ID. The server forwards these messages only within the pairing. After exchanging SDP, clients can also exchange `VoiceAudioState` and `VideoIntent` on that socket. A fatal `RealtimeError` or a closed socket ends the direct session.

The `DirectCallPeer` payload is additive and emitted only on the new endpoint. Existing clients and servers can continue to use the SFU endpoint with the current protocol major. Deploy the updated control server before using direct calls with the updated desktop clients. Signaling and room state are ephemeral.
