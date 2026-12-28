# Phase 6 validation and release status

Relay remains a release candidate. The checks below cover a local Windows x64 host and disposable PostgreSQL 17. Public deployment and stable distribution depend on the release gates below.

## Assessment and corrections

The starting revision was `86b65d5`. The workspace implements three communication paths with distinct failure boundaries. The control server owns PostgreSQL accounts, sessions, memberships, and chat. Clients use REST for management and a bounded Protobuf WebSocket for text and recovery. The SFU uses a separate signaling WebSocket and renewable PostgreSQL-backed room leases, then forwards media over WebRTC. The desktop persists scoped history and an outbox in SQLite, and stores saved credentials in Windows Credential Manager. Native capture, encoding, playout, and the renderer have independent workers or task boundaries.

The baseline built on Windows and passed 37 workspace tests and 10 PostgreSQL tests. The PostgreSQL suite uses simulated Discord, Google, Steam, and generic OIDC exchanges with the real Relay handlers and persistence. It exercises invitation redemption, ownership conflicts, last-method protection, verification, linking and unlinking, and the resulting Relay sessions across REST, realtime, and media. The earlier voice, video, and desktop guides describe lab tests with varying hardware, workload, and build settings. Each result qualifies its tested path only.

| Impact | Finding | Correction or disposition |
| --- | --- | --- |
| High | A failed federation configuration could change the default registration policy. | Require a valid origin and at least one enabled provider when federation is configured. Reject an invalid explicit password registration policy. |
| High | A database error while processing a text command could mark an unacknowledged draft as failed. | Reconnect on command-level availability failures. Retain pending commands and their message keys and let permanent rejections drive the failed state. |
| High | An SFU shutdown exited the process without draining peers. Operators had no SFU probe. | Stop new admission, close active peers within the shutdown deadline, and provide loopback probes. |
| High | Deployment and backup procedures covered development startup but had no automated restore verification. | Add Linux service and reverse proxy examples, a PostgreSQL backup and restore helper, and a restore drill in CI. |
| Medium | A membership or publication change in one room woke every connected SFU session. | Notify only the affected room. The regression test observes a notification for the local room and zero for the unrelated room on both join and leave. |
| Medium | Mouse users could discover the call-bar mute and deafen icons through tooltips. Keyboard users had no shortcut for those actions. | Add focused-window shortcuts and document the keys. |

See the [operations ADR](adr/0010-operational-isolation.md), [self-hosting runbook](operations.md) and [desktop release guide](desktop-release.md).

## Build and policy checks

The Windows locked debug and optimized builds passed. Formatting, Clippy with warnings denied, the 49 workspace tests, 10 PostgreSQL-backed tests, Buf formatting and lint, and cargo-deny's advisory, source, ban and license policies passed. The MSVC linker still reports duplicate object names in the bundled OpenH264 library. The local unsigned preview archive was checked against the optimized executable. Provisioned Authenticode signing, creation of the installer, the publishing workflow, and clean-machine update behavior remain unverified.

## Persistence, recovery and protocol validation

- Restored a custom-format PostgreSQL 17 backup into a separately named database. Digests and counts matched all 12 tables, including 5,028 messages, 25 users, eight linked identities, 24 sessions, memberships and migration history. Ran the database and authorization suite against the restored database.
- Assembled a disposable database from the four pre-federation migrations and their recorded checksums. The current server applied the federation migration while preserving a seeded account, owner role, channel and message.
- Ran the realtime network-proxy test with a 30-second interruption. After restoration, it reconnected and replayed the missing messages in 4.31 seconds on this host under concurrent build activity. This is a single recovery sample.
- Exercised authenticated group voice, ICE restart, signaling resumption and media lease revocation over loopback. The Windows suite also exercises packet gaps, room isolation, group H.264 and voice, and selective subscriptions. The new shutdown test confirms participant and room cleanup and refusal of new admission.
- Paused PostgreSQL while both release services were running. Control liveness returned 204 and readiness returned 503. Readiness returned to 204 after PostgreSQL resumed, without a control process restart.
- NGINX accepted the sample configuration with a disposable local TLS certificate. Production certificates, the Linux service unit lifecycle, and externally routed WebRTC and TURN still require a deployment drill.

## Performance measurements

The Windows x64 host ran build 26300 on a Ryzen 5 7600X and GeForce RTX 5060 Ti. Each optimized test process hosted the SFU and its synthetic peers over loopback. The six-second comparison used three active voice peers. The combined workload added a 720p Vulkan H.264 publisher and two viewers. The baseline used the saved pre-change binary for the same probe. Process CPU time and peak working set were sampled every 150 ms.

| Workload | CPU seconds before / after | Peak working set before / after | Voice packets before / after |
| --- | ---: | ---: | ---: |
| Three voice peers | 0.94 / 0.33 | 18.5 / 27.9 MiB | 1,800 / 1,794 |
| Voice and 720p Vulkan video | 1.83 / 1.91 | 208.9 / 208.7 MiB | 1,800 / 1,800 |

The mixed probe averaged 4.23 / 4.88 ms per encoded frame and 2.34–2.39 / 3.57–3.96 ms per decoded frame before / after. All four runs reported zero SFU ingress and egress drops. One short sample per combination cannot establish a performance trend. The room-local regression establishes the work removed by the change. Steady-state single-room measurements do not exercise unrelated-room churn.

The updated release also ran 20 voice peers across two rooms of ten for 60 seconds. It received 60,000 packets, forwarded 540,000 and recorded zero SFU ingress or egress drops. All participants and rooms were released. The combined process sampled 46.0 CPU seconds and 74.5 MiB peak working set. These measurements cover synthetic PCM and RTP transport. Desktop idle, physical devices, WAN media, and gaming require separate measurements.

```powershell
$env:RELAY_VIDEO_PROBE = 'video'  # Repeat with 'voice'.
cargo test --release --locked -p relay-media-server --features hardware-video --test group_video compare_voice_and_video_workloads -- --ignored --nocapture
$env:RELAY_VOICE_LOAD_PER_ROOM = '10'
$env:RELAY_VOICE_LOAD_SECONDS = '60'
cargo test --release --locked -p relay-media-server --test group_voice concurrent_room_load -- --ignored --nocapture
```

## Release gates

| Priority | Evidence still needed |
| --- | --- |
| Release blocker | Build, install, upgrade, uninstall, and recover the Windows package on a clean supported system. Verify the publisher using a provisioned Authenticode identity and exercise the authenticated update feed, including an interrupted download and failed launch after upgrade. Confirm the required notices for bundled native components. |
| Release blocker | Verify each enabled identity provider with operator-owned registrations and real accounts. Exercise an outage while existing sessions continue, and verify account and session revocation across the deployed proxy and SFU. |
| Release blocker | Exercise remote HTTPS/WSS, direct and relay-only ICE, network transitions and constrained WAN paths from independent hosts. Verify that the service keeps voice intelligible while degrading video. |
| Release blocker | Run a 24-hour mixed workload with repeated joins and leaves. Profile desktop idle and physical calls, including mic-to-speaker latency, GPU and audio health, current default devices, suspend/resume, display scaling, accessibility and gaming frame times. Repeat on representative Windows and GPU configurations, including software fallback. |
| High | Document and exercise upgrade, account recovery and recovery-point procedures on the intended instance. Establish retention, alerting and protected off-site backup storage. |
| Medium | Expand keyboard navigation and assistive-technology coverage. Add a voluntary sanitized diagnostic export and exercise support workflows under degraded network and device conditions. |

The [voice guide](voice.md), [video guide](video.md) and [desktop guide](desktop.md) describe earlier tests and platform limitations. The release workflow and signing procedure require administrator-provided credentials and a configured feed.
