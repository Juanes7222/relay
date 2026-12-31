# Group voice development

The media service forwards Opus between members of the same room. The voice CLI plays through the initially selected system output and enables capture only when an input is explicitly selected. Use headphones for microphone sessions on the same machine.

## Direct calls over LAN or VPN

Use two current Relay Desktop clients and a current control server. Connect both computers to a LAN or a VPN that allows them to reach each other over UDP. Sign in with distinct accounts that can join the same voice channel. On both clients, right-click that channel and select **Join direct (LAN/VPN)**. Enable the microphone or select a capture source after connecting. The connection details identify the WebRTC route as **Direct to peer** once ICE stats are available.

The first participant waits for the second. Each channel has one direct-call slot for two participants. To talk with a larger group or use the SFU media route, leave the direct call and click the channel or choose **Join group call**. The two modes have independent participant rosters. Leaving, losing signaling, or losing access to the channel ends the direct call. Both users can rejoin after a connection failure.

The direct route uses local ICE candidates. By default, the desktop gathers addresses from IPv4 interfaces. To select a specific LAN or VPN interface, set `RELAY_DIRECT_MEDIA_IP` to that computer's address on the interface before launching Relay. Each computer can use a different address. Allow the desktop to exchange UDP on that interface if the local firewall blocks it. A VPN can relay its own tunnel traffic even when Relay's connection details show a direct WebRTC route. Participants receive each other's advertised ICE addresses as part of signaling.

Remote access to the control server still uses HTTPS and WSS. The control server can run with the SFU stopped. The direct call uses neither Relay's SFU nor its configured STUN or TURN services. See the [direct-call ADR](adr/0016-direct-lan-calls.md) for the transport and authorization details.

## Join an authenticated room

Start PostgreSQL and the control server. Enable the private media listener with `RELAY_MEDIA_AUTH_PORT` and `RELAY_MEDIA_NODE_TOKEN` as described in the [backend guide](backend.md#media-authorization-contract). Create a voice channel in a community and invite the participants. Each participant needs their own account session.

In the SFU terminal, set the same node token as the control server. Start the SFU with the origin of the private loopback listener.

```powershell
$env:RELAY_MEDIA_AUTH_ORIGIN = 'http://127.0.0.1:8082'
cargo run --locked -p relay-media-server
```

In each client terminal, set the account session and community ID from the control API. Use the channel UUID as the room path. Playback is enabled on the initially selected output. Include `--microphone` to authorize capture from the initial default input.

```powershell
$env:RELAY_CONTROL_ORIGIN = 'http://127.0.0.1:8080'
$env:RELAY_SESSION_TOKEN = $account.token
$env:RELAY_COMMUNITY_ID = $community.id
cargo run --locked -p relay-media-server --bin relay-voice -- "ws://127.0.0.1:8081/voice/$($channel.id)" --microphone --interactive
```

The control server validates membership and channel roles before issuing a one-time 60-second grant. The SFU claims it and renews the resulting 15-second lease every two seconds. Denied or failed renewal ends forwarding. Calls support up to 12 peers per room and 48 across the SFU, with one participant per user per room. Signaling can resume for up to 12 seconds after an abrupt cut while media remains healthy. The client tries resumption before rebuilding the peer. A fresh peer requests a fresh grant. During a media-path interruption the SFU can restart ICE with fresh candidates.

## Audio controls and devices

List available device IDs with `cargo run --locked -p relay-media-server --bin relay-voice -- --list-devices`. Pass `--input ID` or `--output ID` to select endpoints independently. By default playback and explicitly enabled capture pin the initial hardware IDs, so unplugging a headset does not select different hardware. The worker checks for the selected device once per second and reopens it with its current format. Errors in one direction allow the other direction and the peer connection to continue.

`--interactive` enables `mute`, `unmute`, `deafen`, `undeafen`, `volume USER GAIN`, `input ID`, `output ID`, and `status`. Gain is a linear multiplier from 0 to 2. Use `output default` to opt into following the system output or `output off` for silence. Use `input off` to close capture. The status lists device IDs, input peak, local activity, active audio sources, and playout counters. To exercise the Push-to-Talk interface add `--ptt` and enter `press` and `release`. The SDK accepts key state directly. A lost connection clears a held key. OS-wide key binding belongs to the desktop phase.

RNNoise suppression, AGC2, and VAD are enabled for microphone capture by default. VAD is an indicator with a 200 ms hold. Use `--aec` when using speakers, `--dtx` to enable Opus DTX, or `--no-dsp` to bypass capture processing. AEC3 receives the samples committed by the playback callback, including silence during deafen, and uses the device timestamps for a delay estimate. AEC is opt-in pending physical acoustic validation.

## Standalone development mode

For local synthetic development, set `RELAY_MEDIA_DEV=1` and the same random `RELAY_MEDIA_TOKEN` in the server and client terminals. Use at least 24 visible ASCII characters and keep it out of Git. Run the executable as above with a simple room name such as `/voice/example`. Keep standalone signaling on loopback and out of reverse proxy routes. The standalone API and synthetic tests can still exercise direct and relay ICE without a database.

## Network configuration

The SFU serves loopback liveness and readiness probes on its signaling port. On shutdown, it stops accepting new sessions and drains connected peers with a five-second deadline. Membership and publication changes wake only peers in the affected room.

By default peers gather UDP candidates on loopback. Set `RELAY_MEDIA_IP` to the local address to bind, or use `0.0.0.0` for IPv4 interfaces. For a remote development client, terminate TLS at a reverse proxy that supports WebSocket upgrades and forwards to the loopback service. Use the resulting `wss://` URL in the client.

| Variable | Purpose |
|---|---|
| `RELAY_ICE_URL` | Optional STUN or TURN URI |
| `RELAY_ICE_USERNAME` | TURN username |
| `RELAY_ICE_CREDENTIAL` | TURN credential |
| `RELAY_ICE_RELAY_ONLY` | Set to `1` to gather relay candidates only |

Set the ICE variables on the endpoints that need them. TURN TLS verifies the server name against WebPKI roots. For authenticated clients, configure the control server with RELAY_TURN_URL and RELAY_TURN_SHARED_SECRET and configure Coturn with the matching static-auth-secret and use-auth-secret. The grant carries TURN credentials valid for at most one hour, bounded by the account session. The SFU has its own ICE settings. For long relay calls, a fresh peer can obtain fresh credentials. Connection state, ICE RTT, estimated outgoing bandwidth, RTP loss and jitter, buffer behavior, and audio underruns and overruns are reported locally. The proxy must preserve the Relay-Voice-Resume upgrade header in both directions. Keep it and Authorization out of logs. Clients use HTTPS for remote control calls, WSS for remote signaling, and DTLS-SRTP for media.

## Exercise the pipeline without devices

```powershell
cargo test --locked -p relay-media-server --test group_voice -- --nocapture
```

The test opens real WebSocket and UDP sockets. Three clients send Opus simultaneously and decode and mix the other two streams. A fourth client checks room isolation. The test cuts one client's WebSocket without a close frame, verifies room cleanup, and reconnects that client. Subsequent RTP sequence gaps exercise isolated and burst losses, FEC attempts, and Opus concealment. Statistics include the interval from test start to the first decoded sample and the WebRTC handshake time for the returning client. Those timings exclude microphone and speaker latency.

Voice starts with a 40 ms playout target. A contiguous second 20 ms packet arriving after 8–35 ms on a stable stream permits a 20 ms target. The mixer retains Opus loss recovery, increases buffering under jitter up to 120 ms and resets after prolonged gaps. Shared screen audio keeps a minimum 40 ms target for synchronization. To measure synthetic input through local WebRTC and the mixer, run `cargo test --release --locked -p relay-media-server --test group_voice opus_pulse_to_mixed_audio -- --ignored --nocapture`.

To exercise Coturn with this test, configure `RELAY_ICE_URL`, credentials, and `RELAY_ICE_RELAY_ONLY=1` in the test environment. Each WebRTC peer will use the relay policy, while the test's WebSocket endpoints remain on loopback.

## Verification snapshot

The optimized Windows x64 loopback run produced the first mixed samples in about 47–53 ms. The replacement peer connected in 3.5 ms after a signaling cut. Selected-pair ICE RTT ranged from 0.09 to 0.23 ms. The isolated and burst losses accounted for eight missing frames at each receiver, with four FEC attempts and four concealment frames. An additional optimized run sampled about 19 MiB peak working set and 0.05 CPU seconds over 3.3 elapsed seconds for the single process hosting the SFU and four synthetic clients.

The Linux container run passed with direct ICE and with UDP relay-only ICE through Coturn. The replacement handshake took about 50 ms on the direct path and 2.1 seconds through Coturn. The Windows CLI also joined a room with microphone capture disabled and ran the CPAL playback path using silence. These checks describe local behavior on the test machine.

## Integration limits

The authenticated integration test uses real PostgreSQL, HTTP, WebSockets, ICE, and Opus. To run it against disposable PostgreSQL, set the environment from the backend guide and run:

```powershell
cargo test --locked -p relay-server account_voice_room_admission_resume_and_revocation -- --ignored --nocapture
```

The Windows debug integration run first decoded account-authorized Opus at about 76 ms on loopback. Audio remained available during a 600 ms signaling cut. The proxy accepted the resumption socket about 176 ms after the TCP route returned, and the resumed participant received a new publisher after renegotiation. Explicit ICE restart recovered audio in the same call. Membership revocation removed the active peer in about 1.15 seconds. The Windows CLI also opened, disabled, and reopened a CPAL output during a playback-only call. In a separate standalone CLI run, a full rejoin completed 13.0 seconds after the route returned from a 30-second TCP cut.

To stress two concurrent rooms with synthetic clients, optionally set `RELAY_VOICE_LOAD_PER_ROOM` and `RELAY_VOICE_LOAD_SECONDS` and run:

```powershell
cargo test --release --locked -p relay-media-server --test group_voice concurrent_room_load -- --ignored --nocapture
```

Without a custom ICE URL or media IP, runs of at least ten seconds also check that each receiver accepts at least 90% of expected packets into playout and reports at most one missing frame per ten expected packets. This is a regression check for excessive queuing on loopback. See the [pacing measurements](runtime-performance.md#voice-playout) for the receiver counters.

In one optimized Windows x64 loopback run, 20 synthetic peers published simultaneously for 20 seconds in two rooms of ten. The SFU received 20,000 packets and forwarded 180,000, with zero ingress or egress drops. The first decoded PCM appeared after 54–60 ms across the peers. The combined test process peaked at 73.5 MiB working set and used 17.0 CPU seconds over 20.9 seconds of wall time. The test uses generated PCM without physical audio devices or capture DSP.

Signaling resumption preserves existing media while waiting for a socket. A cut during SDP negotiation can trigger a full rejoin. ICE is gathered into SDP. Physical device swaps, microphone-to-speaker latency, acoustic echo quality, WAN bandwidth transitions, and 24-hour stability require separate measurements. Temporary TURN credentials are refreshed when rebuilding the client peer. The service does not record audio.
