# Video and screen sharing

## Start and stop a share

Start the control server and SFU as described in the [voice guide](voice.md). Use a Windows desktop client and join a voice room with an account that has channel access.

1. Choose **Camera** or **Share screen** next to the microphone controls. In narrow windows, use the camera or monitor icon. The call bar explains when video is unavailable. Use **Change source** in the header to replace a live source. Switch between **Windows**, **Displays**, and **Cameras**. Relay takes one local snapshot at a time for up to six windows or displays per page. Select **Preview cameras** to take camera snapshots. **Hide previews** clears the images. Refresh to update the list and its snapshots, or filter longer lists by name. If a snapshot is unavailable, you can still select the source to try a full preview.
2. Select one source to open a private preview. The back arrow closes the preview and lets you choose again. **Cancel** or **Esc** returns to the room. Replacing a live source of the same type stops that share when you select the new source.
3. Choose a quality profile. The profile applies to both outgoing tracks. For displays and windows, audio defaults to **No shared audio**. **Selected application** captures the selected window’s process and its descendants. **System audio (excluding Relay)** captures other processes. Windows must support process loopback for either scope.
4. Once the preview appears, confirm **Enable camera**, **Share window**, or **Share display**. A camera and a screen share can run together. Use **Stop camera** or **Stop sharing** in the call bar from any page. A full WebRTC rejoin requires a fresh confirmation.
5. Under **Live now**, choose **Watch** to receive a stream. Up to four selected streams appear in a grid. The speaker button mutes shared audio independently of voice. Expand a stream to hide the sidebar and other videos. Press **Esc** or use the minimize button to return to the grid. Expanding a stream keeps existing subscriptions and audio settings. **Stop watching** removes the room subscription.
6. Switch to a text channel or another page to keep the last selected or expanded stream in a floating, always-on-top window. Hover over the video to reveal its controls. Drag the picture or its header to move the window. On Windows, drop it near a corner to align it with the monitor’s work area. Drag an edge or corner to resize without snapping. Relay remembers the position and size until it exits. The next arrow cycles through selected streams. Use the speaker to toggle shared audio, the expand control to return to the room, or **X** to stop watching the current stream without disconnecting voice.

The floating player reuses the selected decoder and displays one stream at a reduced presentation rate. Other room selections resume when you return, except for cameras already visible in the optional game overlay. Sending Relay to the tray hides the player. Leaving voice, switching voice rooms or losing access removes it. Like other desktop windows, it may appear in a full display share.

Capture failures and removed sources appear in the voice room. The Windows permission and source controls apply to each source individually. Window capture selects one window, including when the audio option covers its wider application process tree. Protected surfaces depend on Windows capture policy.

Assign **Stop sharing screen** or **Toggle camera** under **Preferences → Shortcuts**. On Windows, assigned shortcuts also work while another app is focused. Stop sharing withdraws the screen and its audio. The first camera toggle opens the camera picker for preview and confirmation. After confirmation, the shortcut can stop and restart that camera within the same media session. A new call or full media rejoin requires a fresh confirmation.

## Quality and compatibility

| Profile | Maximum requested video | Target bitrate ceiling |
| --- | --- | --- |
| Documents | 1920 × 1080 at 15 FPS | 2 Mbps |
| Games | 1280 × 720 at 30 FPS | 3.5 Mbps |
| 720p 60 FPS | 1280 × 720 at 60 FPS | 6 Mbps |
| 1080p 60 FPS | 1920 × 1080 at 60 FPS | 10 Mbps |
| Video playback | 1920 × 1080 at 30 FPS | 4.5 Mbps |
| Economy | 1280 × 720 at 15 FPS | 1 Mbps |

Relay preserves the source aspect ratio. Quality steps down with the uplink GCC estimate and with slow encoding, and increases after a stability interval. The sender avoids frame readback and encoding when there is no viewer. The SFU can pause a constrained subscriber's downlink independently. The app reports the backend in use and, in the diagnostics view, effective send FPS, compressed payload bitrate, encoder turnaround, and local frame drops.

The two 60 FPS options are opt-in. For simultaneous Full HD, select **1080p 60 FPS** in the preview. When viewers are watching both outgoing tracks, Relay targets 1920 × 1080 at 30 FPS for the camera and 60 FPS for the screen. The shared allocation reserves 256 kbps for audio and allows 12.5% overhead on the video payload. The camera gets up to 4.5 Mbps and the screen up to 10 Mbps. Both ceilings fit at an estimated uplink of about 16.6 Mbps. The SFU allows a higher-rate stream to use spare capacity when the combined measured rates fit a viewer's downlink.

The 1080p60 stream steps down to 720p60 below 7.5 Mbps of payload budget. Both 60 FPS options step down to 30 FPS or less below 4.5 Mbps or during sustained encoding pressure. A camera must expose a compatible capture mode. Actual frame rates also depend on exposure, display updates and available resources. The room view targets up to 60 FPS per stream and the floating player targets 30 FPS. The receiver keeps at most three decoded frames per stream waiting for paired audio and coalesces overdue frames.

Windows capture uses Windows Graphics Capture and the Media Foundation camera backend. Relay prepares the shared Vulkan Video device during preview or subscription when the driver supports it. OpenH264 is included in the build as the software fallback. Set `RELAY_VIDEO_SOFTWARE_ONLY=1` before launching Relay to exercise that path explicitly. Both hardware and software send H.264 Baseline in packetization mode 1, with Level 4.2 for 1080p60. VP8, AV1, multiple quality layers, and custom per-parameter controls remain future work. The Iced renderer consumes RGBA buffers. The current bridge uses CPU readback and conversion between Windows capture, codec input, and presentation.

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

For the comparative loopback probe, run the following once with `RELAY_VIDEO_PROBE=voice` and once with `RELAY_VIDEO_PROBE=video`. Both modes send three concurrent voice feeds. Video mode adds one H.264 publisher and two decoders. Set `RELAY_VIDEO_PROBE_MODE` to `720p60` or `1080p60` for six seconds of timestamped synthetic frames after setup. The probe measures from immediately before encoding to decoded RGBA on the same host. It excludes physical capture, display and setup. Sample the test process's CPU time and peak working set independently of the Cargo build.

With camera permission, set `RELAY_VIDEO_TEST_CAMERA` to the camera's exact device name without the “Camera · ” prefix. Run `cargo test --release --locked -p relay-desktop camera_capture_cadence -- --ignored --nocapture` for a local 1280 × 720 MJPEG camera supporting 30 FPS. The probe compares Media Foundation reads, JPEG conversion and delivery of RGBA frames. It reports frame intervals and queue drops without saving images. When a camera already supplies the selected live rate, Relay follows its clock. Preview and lower bandwidth modes retain software pacing.

With explicit permission for that camera and a dedicated animated test window, set `RELAY_VIDEO_TEST_WINDOW` to its exact title and run `cargo test --release --locked -p relay-desktop simultaneous_native_camera_window_and_voice -- --ignored --nocapture`. Without `RELAY_VIDEO_TEST_CAMERA` this test opens the first camera. It uses local WebRTC, synthetic voice and no system audio. The default test covers 15 seconds of simultaneous delivery to the app before rendering.

Set `RELAY_VIDEO_PROBE_MODE=1080p60` for the 30-second Full HD run. Use a 1920 × 1080 animated window in physical pixels and a 1080p30 camera. The probe checks every decoded image during the simultaneous sample, requires at least 29 camera and 58 window frames per second on average, and checks for missing audio frames and SFU drops. It reports the median, p95 and maximum frame interval for each stream.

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
