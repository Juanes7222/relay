# ADR 0008 Room video and screen sharing

Status **Accepted**

## Context

The desktop already holds an authenticated, renewable lease on the media node. Video must use the same room authority and media transport and must coexist with the voice worker and Iced renderer.

## Decision

- Extend the existing WebRTC peer with two H.264 uplinks and a separate Opus share-audio uplink. Peers opt in during the WebSocket upgrade. The SFU assigns opaque publication IDs scoped to a room and validates a viewer's subscription targets against that room. Voice-only clients keep the existing SDP flow. The SFU forwards RTP payloads and assigns transport-local SSRCs. No media passes through the Protobuf socket.
- Use Windows Graphics Capture for displays and windows, Media Foundation for camera enumeration and capture, and WASAPI process loopback for shared sound. System scope excludes Relay's process tree. Application scope includes the selected window's process tree. Authorize local capture through an explicit preview and transmission through a separate confirmation.
- Treat a camera shortcut press as explicit transmission intent for the source already confirmed in that media session. Revalidate the device and wait for a fresh frame before republishing. A full rejoin discards the remembered source and requires preview and confirmation again.
- Prefer a hardware H.264 Baseline encoder and decoder through the Windows Vulkan Video driver via `gpu-video`. Use bundled OpenH264 when the driver, profile, or codec is unavailable or fails. Use the software Iced renderer and bounded CPU buffers for RGBA presentation. Capture currently reads the D3D11 surface back before scaling and conversion to codec input.
- Use the existing WebRTC.rs NACK, GCC, TWCC, and pacer pipeline. Cap video allocations below GCC's estimate and reserve capacity for voice. On the downlink, suspend individual video forwarding when the subscriber's allocated share is too small. Deliver RTCP PLI to the encoder through the SFU and keep requests rate-limited.
- Subscribe on demand, with up to four concurrently selected remote video publications per client. Keep a negotiated downlink dormant while its publication exists so switching views can resume without a new SDP exchange. Closing the source withdraws its publication. Leaving the call or losing the room lease releases every track.

## Alternatives considered

An additional conferencing SDK would compete with the existing WebRTC and room lifecycles. A recorder-oriented Windows transcoder would need a container and muxing path before Relay could recover individual access units. Vulkan Video exposes access units directly and offers both encode and decode through existing Rust bindings.

## Consequences

Windows drivers must expose H.264 Baseline through Vulkan Video to accelerate publication. Codec operations and capture are isolated from the voice worker. Native D3D11 texture sharing, multiple encoded layers, and per-engine resource measurements remain separate improvements. See the [video guide](../video.md) for the current capabilities.
