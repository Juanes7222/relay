# Video and screen sharing

## Start and stop a share

Start the control server and SFU as described in the [voice guide](voice.md). Use a Windows desktop client and join a voice room with an account that has channel access.

1. Open **Capture sources** and select a camera, display, or window. The preview remains local.
2. Choose a quality profile. For a display or window, choose whether to share audio. The default is **No shared audio**. **Selected application audio** captures the selected window's process and its descendants. **System audio (excluding Relay)** captures other processes. Windows must support process loopback for either scope.
3. Confirm **Enable camera** or **Share this source**. Relay shows active sources in the call bar, including when you switch to text chat. A camera and a screen share can run in the same call.
4. Use **Watch** to receive a stream. Up to four remote streams can be selected at once. **Mute shared audio** changes local playback independently of microphone volume. Leaving the room view suspends incoming video and paired audio until you return.
5. Use **Stop camera** or **Stop sharing** in the call bar. Selecting another source replaces the previous source of that kind and opens a local preview. A full WebRTC rejoin requires a fresh confirmation before capture resumes.

Capture failures and removed sources appear in the voice room. The Windows permission and source controls apply to each source individually. Window capture selects one window, including when the audio option covers its wider application process tree. Protected surfaces depend on Windows capture policy.

## Quality and compatibility

| Profile | Maximum requested video | Target bitrate ceiling |
| --- | --- | --- |
| Documents | 1920 × 1080 at 15 FPS | 2 Mbps |
| Games | 1280 × 720 at 30 FPS | 3.5 Mbps |
| Video playback | 1920 × 1080 at 30 FPS | 4.5 Mbps |
| Economy | 1280 × 720 at 15 FPS | 1 Mbps |

Relay preserves the source aspect ratio. Quality steps down with the uplink GCC estimate and with slow encoding, and increases after a stability interval. The sender avoids frame readback and encoding when there is no viewer. The SFU can pause a constrained subscriber's downlink independently. The app reports the backend in use and, in the diagnostics view, effective send FPS, compressed payload bitrate, encoder turnaround, and local frame drops.

Windows capture uses Windows Graphics Capture and the Media Foundation camera backend. Vulkan Video H.264 acceleration is selected at runtime when the driver supports it. OpenH264 is included in the build as the software fallback. Set `RELAY_VIDEO_SOFTWARE_ONLY=1` before launching Relay to exercise that path explicitly. Both hardware and software send H.264 Baseline in packetization mode 1. VP8, AV1, 60 FPS, multiple quality layers, and custom per-parameter controls remain future work. The Iced renderer consumes RGBA buffers. The current bridge uses CPU readback and conversion between Windows capture, codec input, and presentation.

Windows process loopback requires a supported Windows build and audio route. The implementation uses a 48 kHz mono Opus track for shared audio and preserves the separate microphone track and its DSP. RTP clocks and RTCP sender reports align screen presentation to the paired audio buffer when available. This estimates receiver playout timing. Physical speaker/display skew and network-dependent drift still need measurement. Linux can receive with the software codec. Local capture is available on Windows. [Microsoft process loopback requirements](https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/applicationloopbackaudio-sample/)

The SFU uses the existing encrypted media session and room leases. Clients with video capability negotiate H.264 and opt in to the ephemeral publication catalog. While present in the room, a user can choose which authorized streams to watch. A peer with an expired lease loses access to both voice and video. Video negotiates a separate RTX payload and uses bounded packet history for NACK, rate-limited keyframe requests, and deadline-based purging.

## Validation

```powershell
cargo test --locked -p relay-media-server --test group_video -- --nocapture
cargo test --locked -p relay-server account_voice_room_admission_resume_and_revocation -- --ignored --nocapture
cargo test --release --locked -p relay-media-server --features hardware-video --lib hardware_round_trip -- --ignored --nocapture
cargo test --locked -p relay-desktop native_capture_and_shutdown -- --ignored --nocapture
cargo test --locked -p relay-desktop native_preview_publish_subscribe_and_stop -- --ignored --nocapture
```

Set `RELAY_DATABASE_URL` to a disposable PostgreSQL database for the authenticated test. The native smoke tests open the first available display and camera and check source shutdown. The desktop runtime test confirms that preview remains local, then publishes, subscribes, decodes, drops video quality in response to a constrained estimate, and withdraws the stream. Set `RELAY_VIDEO_TEST_WINDOW` to a test window's title to exercise window capture. To run `application_audio_isolation`, have the selected process play a 440 Hz tone and a different process play an 880 Hz tone. The checks report measurements without saving captured media.

On Windows 11 build 26300, the release Vulkan test completed 20 synthetic 1280 × 720 encode, hardware decode, and software interoperability iterations in 84.7 ms after setup. The display, window, and camera smoke tests produced their first preview frames in 229 ms, 183 ms, and 542 ms, respectively, including device startup in a debug build. The desktop runtime published both a display and a test window through the SFU in separate runs, then paused video under a constrained bandwidth estimate and withdrew the publication on stop. In the two-process WASAPI test, the selected process's tone was about 33 dB above the other process's tone in isolated capture. System capture received both tones at similar levels. The tests use synthetic tones and report measurements without saving captured content.

For the comparative loopback probe, run the following once with `RELAY_VIDEO_PROBE=voice` and once with `RELAY_VIDEO_PROBE=video`. Both modes send three concurrent voice feeds. Video mode adds one 720p H.264 publisher and two decoders. Sample the test process's CPU time and peak working set independently of the Cargo build.

```powershell
cargo test --release --locked -p relay-media-server --features hardware-video --test group_video compare_voice_and_video_workloads -- --ignored --nocapture
```

One six-second release loopback comparison used an AMD Ryzen 5 7600X Windows host. The measurements cover one process hosting the SFU and all three test clients. Video decode time includes conversion to RGBA. Each pass received all 1,800 voice packets, with zero SFU ingress or egress drops.

| Workload | Sampled CPU time | Peak working set | Mean video encode | Mean video decode |
| --- | --- | --- | --- | --- |
| Voice | 0.11 s | 18.6 MiB | — | — |
| Voice and 720p Vulkan Video | 1.56 s | 209.3 MiB | 3.44 ms | 1.83–1.87 ms |
| Voice and 720p OpenH264 | 1.97 s | 86.9 MiB | 4.52 ms | 1.76–1.78 ms |

Use isolated client profiles and an authorized room for interactive tests. Exercise capture switch, independent sender and viewer stop, audio scope, subscriber throttling, service restart, and revocation. For representative performance validation, record the same workload with the client idle, with voice, and with screen sharing. Compare CPU, working set, GPU video engines, FPS, frame times, audio underruns, capture-to-render latency, and paired A/V skew. Long sessions, gaming workloads, constrained internet links, and mixed GPU fleets remain unmeasured.
