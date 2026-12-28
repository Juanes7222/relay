# Group voice development

The media service forwards Opus between members of the same room. The voice CLI uses the default system output and enables the default microphone only with `--microphone`. Use headphones for microphone sessions on the same machine.

## Run a room

Set the same `RELAY_MEDIA_TOKEN` in the server and client terminals. Use a generated secret of at least 24 visible ASCII characters and keep it out of Git. The token grants access to the rooms on this development server. The [control backend's voice grant contract](backend.md#media-authorization-contract) is available for future SFU admission integration.

```powershell
cargo run --locked -p relay-media-server
```

In separate terminals, start clients with the same room URL. Omit `--microphone` for playback only.

```powershell
cargo run --locked -p relay-media-server --bin relay-voice -- ws://127.0.0.1:8081/voice/example --microphone
```

The signaling service listens on `127.0.0.1:8081`. Set `RELAY_MEDIA_PORT` to change the port. Room names use at most 64 ASCII letters, digits, hyphens, and underscores. The default quota is 12 participants per room and 48 signaling connections across the service.

## Network configuration

By default peers gather UDP candidates on loopback. Set `RELAY_MEDIA_IP` to the local address to bind, or use `0.0.0.0` for IPv4 interfaces. For a remote development client, terminate TLS at a reverse proxy that supports WebSocket upgrades and forwards to the loopback service. Use the resulting `wss://` URL in the client.

| Variable | Purpose |
|---|---|
| `RELAY_ICE_URL` | Optional STUN or TURN URI |
| `RELAY_ICE_USERNAME` | TURN username |
| `RELAY_ICE_CREDENTIAL` | TURN credential |
| `RELAY_ICE_RELAY_ONLY` | Set to `1` to gather relay candidates only |

Set the ICE variables on the endpoints that need them. TURN TLS verifies the server name against WebPKI roots. Provision TURN credentials through the deployment when testing NAT traversal. Connection state, ICE RTT, estimated outgoing bandwidth, RTP loss and jitter, buffer behavior, and audio underruns and overruns are reported locally. The proxy and development token setup are for trusted testing. Production sessions require user and room authorization.

## Exercise the pipeline without devices

```powershell
cargo test --locked -p relay-media-server --test group_voice -- --nocapture
```

The test opens real WebSocket and UDP sockets. Three clients send Opus simultaneously and decode and mix the other two streams. A fourth client checks room isolation. The test cuts one client's WebSocket without a close frame, verifies room cleanup, and reconnects that client. Subsequent RTP sequence gaps exercise isolated and burst losses, FEC attempts, and Opus concealment. Statistics include the interval from test start to the first decoded sample and the WebRTC handshake time for the returning client. Those timings exclude microphone and speaker latency.

To exercise Coturn with this test, configure `RELAY_ICE_URL`, credentials, and `RELAY_ICE_RELAY_ONLY=1` in the test environment. Each WebRTC peer will use the relay policy, while the test's WebSocket endpoints remain on loopback.

## Verification snapshot

The optimized Windows x64 loopback run produced the first mixed samples in about 47–53 ms. The replacement peer connected in 3.5 ms after a signaling cut. Selected-pair ICE RTT ranged from 0.09 to 0.23 ms. The isolated and burst losses accounted for eight missing frames at each receiver, with four FEC attempts and four concealment frames. An additional optimized run sampled about 19 MiB peak working set and 0.05 CPU seconds over 3.3 elapsed seconds for the single process hosting the SFU and four synthetic clients.

The Linux container run passed with direct ICE and with UDP relay-only ICE through Coturn. The replacement handshake took about 50 ms on the direct path and 2.1 seconds through Coturn. The Windows CLI also joined a room with microphone capture disabled and ran the CPAL playback path using silence. These checks describe local behavior on the test machine.

## Integration limits

The default audio devices remain selected for the lifetime of a CLI session. Device errors stop the client and identify the failing subsystem. Hot switching, echo cancellation, and noise suppression belong to later integrations. The network test covers bounded synthetic playout and signaling loss. Long sessions under clock drift, WAN impairment, ICE restart, and physical capture-to-playback latency require additional verification.
