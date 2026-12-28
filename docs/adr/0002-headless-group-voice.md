# 0002 Headless group voice

Status **Accepted**

## Context

The first multimedia increment needs to exercise independent capture, playback, room membership, signaling, and media forwarding from the Windows workspace. The desktop will consume a headless engine in a later phase.

## Decision

- Keep the media runtime in the media server package and give it a separate development client. Axum carries Protobuf offers and answers over a WebSocket. The SFU controls negotiation and serializes offers. Full ICE gathering bundles the candidates in SDP for this increment.
- Give every connection one audio uplink. Subscribe it to the other active participants in its room. Each subscription uses a distinct outbound RTP stream. The SFU forwards the Opus payload and preserves its sequence and timestamp while assigning the downlink SSRC and negotiated Opus payload type. Transport header extensions are generated for each leg.
- Use the WebRTC.rs GCC estimator and pacer with TWCC on each leg. Read the estimator output when feedback arrives to cap the client encoder target at 32–64 kbps. Use RTCP receiver reports to set the encoder's expected loss percentage. The SFU uses its downlink pacer and a bounded forwarding deadline.
- Use libopus at 48 kHz mono in 20 ms frames, with per-stream ordered playout, Opus FEC attempts and concealment, and a local mix. CPAL callbacks exchange PCM with the worker through preallocated single producer, single consumer rings. Rubato performs device rate conversion and corrects small playback clock differences outside the callback.
- Scope media and signaling sessions to the development SFU. A bearer token authorizes a trusted development group, and the signaling listener binds to loopback. The client requires WSS for a remote signaling URL. WebRTC uses DTLS-SRTP on each leg. Production identity and room authorization will be supplied by the control plane.

## Alternatives considered

A fixed set of preallocated audio slots would simplify negotiation at the cost of stable stream identity and a limit dictated by SDP layout. Dynamic subscriptions keep each publisher identifiable at the receiver. Pure peer-to-peer voice would send an additional copy of each microphone stream per listener and would bypass the room authority.

## Consequences

The service bounds participants, signaling frames, ingress rate, subscription history, and egress queues. Dropping a signaling connection releases the participant and its forwarding tasks. The development client uses full-jitter reconnects and rebuilds the peer after an interruption that outlasts the recovery window. Production session resumption, trickle ICE, and explicit ICE restart are follow-up work.

The receiver adjusts its target delay within 40–120 ms using observed RTP jitter. It can insert an Opus concealment frame while increasing depth and trim excess buffered frames. Integration of a NetEq-class playout engine, long-session drift evaluation, and device switching remain later work. The mixer currently accepts the Relay 20 ms Opus framing.
