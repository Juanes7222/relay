# 0016 Direct calls over LAN and VPN

## Status

Accepted.

## Context

Two desktop users on a mutually reachable network want to exchange voice and video without routing packets through the Relay media service. Relay already authenticates account sessions, authorizes voice channels, and uses WebRTC for SFU calls.

## Decision

- Add an explicit two-person direct call within a voice channel. Participants choose the direct option on both desktops. Standard group voice uses the SFU, and the two modes have independent membership.
- Pair users on the control server by channel after account and membership checks. Limit each account to one direct call at a time. Recheck the session and channel permissions every two seconds. A failure closes the signaling sockets for both peers. The desktop closes its peer connection when signaling ends.
- Forward bounded Protobuf messages between the paired sockets. The first client makes the offer, and the second answers. WebRTC uses UDP host candidates on the chosen LAN or VPN interfaces, with DTLS-SRTP between the two clients. Relay does not integrate with a particular VPN provider.
- Reuse the desktop audio and video engines for Opus voice, H.264 camera and screen sharing, and Opus screen audio. Both clients negotiate their tracks up front. Publication and subscription changes travel over the signaling socket.

## Consequences

The control server is required throughout the call. Clients learn the other participant's advertised ICE addresses. Application-level enforcement closes the connections of Relay clients on revocation. It cannot withdraw transport details already exchanged between peers. Direct calls have no automatic TURN or SFU fallback. Users select the group route if direct calls are unavailable or they want more than two participants.

The signaling hub is in memory. Both WebSocket connections must reach the same control process. Existing SFU and text clients retain their endpoints and protocol version.
