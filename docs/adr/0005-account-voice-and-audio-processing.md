# 0005 Account voice and audio processing

Status **Accepted**

## Context

The standalone SFU proved multi-peer Opus transport. The control server now owns user sessions and channel permissions. The voice engine needs to recover transport independently of the user interface and apply local capture and playback preferences.

## Decision

- Default to account-based SFU admission. Exchange a control session for a one-time room grant, claim that grant through the private control listener, then renew the resulting lease every two seconds. Use the existing channel role policy and revocation cascades. The SFU fails closed on a denied or unavailable renewal. A database claim is atomic. A participant's publications and subscriptions are dropped with the lease.
- Keep binary SDP signaling on the SFU endpoint. An account connection has a random, room-scoped signaling resume credential in the upgrade response. It can reconnect the existing socket within a short grace period while authorization continues and media forwarding remains active. An explicit leave ends the peer. ICE restart uses fresh candidates and existing offer serialization. A full rebuild requests a fresh grant.
- Keep the SFU and native audio worker independent of the GUI. Use CPAL stable device IDs, a separate render reference populated by the playback callback, bounded SPSC rings, and clock correction through Rubato. Default routes initially pin the selected device. System output following is opt-in.
- Use the Sonora WebRTC port for AEC3 and AGC2, and the RNNoise-derived nnnoiseless library for noise suppression and VAD. Run the stages in 10 ms blocks off the device callbacks. Use a 200 ms VAD hold and let local mute, deafen, and push-to-talk override publication. Feed the processed samples into the existing Opus encoder and keep the existing forwarding, TWCC, GCC, and playout architecture.
- Allow Coturn REST credentials to be issued alongside the control grant using the configured deployment secret. SFU TURN access is configured separately. WebRTC continues to use DTLS-SRTP and HTTPS/WSS is required beyond loopback.

## Alternatives considered

Short independent admission grants expire too soon to use for ongoing authorization. A renewable claim preserves the short initial grant and allows current permissions to take effect mid-call. Keeping the authorization calls out of the forwarding tasks avoids adding database latency to individual packets. A control WebSocket proxy or external event bus would add another signaling path. Keeping a bounded reconnection window in the SFU covers signaling interruptions on the existing path.

Using native WebRTC Audio Processing bindings would require a large native build on Windows and Linux. Sonora provides the required components through a Rust API. The system still needs physical acoustic validation to determine appropriate default AEC settings.

## Consequences

The private control listener is part of the voice service's availability boundary. The current window supports resuming while waiting for signaling, and full rejoin covers interrupted negotiation. ICE candidates are gathered in SDP. Trickle ICE and desktop network/device notifications can be added through the same boundaries. Standalone token mode is explicit and exists for synthetic local development. A proxy must keep both bearer and signaling resume credentials out of logs.
