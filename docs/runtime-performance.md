# Chat and voice measurements

These are local development measurements on Windows 11 x64, Ryzen 5 7600X, 32 GB RAM, Rust 1.97.0 and locked dependencies. The Rust probes used release builds. Timing varies with host load and Docker scheduling. The probes do not measure physical audio devices, a WAN connection, game frame times or desktop startup.

## Text delivery

The [realtime test](realtime.md#verify) uses two publishers and an observer through a local TCP proxy. Run `realtime_group_delivery_history_and_reconnect` against disposable PostgreSQL 17.12 in Docker. Leave `RELAY_TEST_TEXT_LONG_OUTAGE` unset. Each run queues 24 messages, checks their order, disconnects the observer, replays missed messages and verifies permission revocation.

Latency starts when the SDK queues the message and ends when the observer receives it. The probes include PostgreSQL commit and authorized delivery. They exclude desktop rendering and local outbox persistence.

### First pass

Five alternating runs of revision `1d2f3a6` and the first round of query changes gave the following medians across runs.

| Metric | Baseline | Updated |
| --- | ---: | ---: |
| Queue to observer p50 | 388 ms | 243 ms |
| Queue to observer p95 | 666 ms | 610 ms |
| Whole burst | 718 ms | 622 ms |

The first pass reduced the number of queries for authorized reads. Its p95 ranged from 334 to 1,663 ms, compared with 411 to 1,195 ms on the baseline. Four of five pairs improved.

### Bounded appends

The [append path](adr/0017-bounded-text-appends.md) removes client-to-database round trips while the writer holds the channel lock. The SDK flushes queued commands together without a timer. Reading one extra row avoids scheduling an empty query when a burst fills a page exactly. SQLx 0.9.1 checks a connection on return to the pool. Relay repeats that check on checkout only after at least one idle second, using [SQLx's conditional ping pattern](https://docs.rs/sqlx/0.9.1/sqlx/pool/struct.PoolOptions.html#method.before_acquire). Session and role decisions remain uncached.

Eight further pairs compared the first pass with the bounded append implementation. The order within each pair alternated. Both versions used the same release profile and PostgreSQL 17.12 container, with separate databases for their migrations. The numbers below are medians of the per-run statistics, except for the last row. Every pair improved on p50 and p95.

| Queue to observer, 24 messages | First pass rerun | Bounded appends |
| --- | ---: | ---: |
| p50 | 243.7 ms | 21.8 ms |
| p95 | 486.2 ms | 31.8 ms |
| Whole burst | 506.3 ms | 31.8 ms |
| Highest p95 among the eight runs | 580.3 ms | 52.6 ms |

The first-pass p50 varied from 97.8 to 298.8 ms and the updated p50 from 10.9 to 35.7 ms. The rerun baseline differs from the earlier five-pair sample. Compare within each experiment. These results do not establish a production latency bound.

### Isolated sends and repeated bursts

Run the [additional probes](realtime.md#verify) separately in release mode against the same PostgreSQL setup. These figures are for the updated code. Percentile columns show medians across runs. The last column is the slowest individual delivery across all runs.

| Probe | Runs | Deliveries per run | p50 | p95 | Worst delivery |
| --- | ---: | ---: | ---: | ---: | ---: |
| One at a time | 5 | 32 | 8.6 ms | 14.5 ms | 116.1 ms |
| Repeated bursts | 3 | 1,920 | 18.6 ms | 42.4 ms | 59.2 ms |

The isolated probe waits for both the receiver behind the TCP proxy and the sender's receipt before the next send. One run reached 108.9 ms at p95, so occasional stalls remain even with no application backlog.

The repeated probe uses a four-worker runtime and eight direct loopback WebSockets. Two publishers each queue twelve messages every 600 ms for ten rounds. Six additional sockets share a third account. All eight clients check the sequence of every delivery before the next round. Across three runs all 5,760 deliveries arrived in order. The median per-run p99 was 50.7 ms. This short probe does not characterize sustained overload, geographically distant peers or database failover.

## SQLite retention

An isolated in-memory SQLite 3.50.4 probe used the desktop cache schema, one account, 25 channels and 3,000 rows. Each of 600 iterations inserted one new row with 320 bytes of data into the next channel in rotation and executed the account eviction query from `SettingsStore::record`. Both runs used one transaction. This measures the insert and eviction SQL only, excluding disk commits, Rust serialization and rendering.

| Account retention | Median | p95 |
| --- | ---: | ---: |
| Original primary key | 642 µs | 1,019 µs |
| Additional account index | 87 µs | 133 µs |

Use `EXPLAIN QUERY PLAN` on the eviction statement before and after applying `20270109000000_cache_retention.sql`. The account index lets SQLite traverse row IDs in reverse without building a temporary sort tree. Acknowledging an already cached message or advancing only the cursor skips both eviction queries. Reading the last 120 messages and their checkpoint uses one snapshot.

## Voice playout

Run the [concurrent room probe](voice.md) with ten synthetic publishers per room, two rooms and ten seconds of direct loopback traffic. Each publisher sends a 20 ms Opus frame 50 times a second. All five runs recorded 10,000 incoming packets, 90,000 SFU forwards and zero SFU drops. The receiver counters below sum all 20 clients. They stop at the end of the exercise without draining the last in-flight packets.

| Voice-only SFU starting estimate | Packets accepted into playout | Late or duplicate | Missing frames | Rebuffer frames |
| --- | ---: | ---: | ---: | ---: |
| 300 kbps, run 1 | 61,396 | 14,655 | 21,654 | 2,146 |
| 300 kbps, run 2 | 61,143 | 14,804 | 21,742 | 2,174 |
| 880 kbps, run 1 | 89,901 | 0 | 0 | 270 |
| 880 kbps, run 2 | 89,909 | 0 | 0 | 180 |
| 880 kbps, regression check | 89,901 | 0 | 0 | 91 |

Both configurations used the same mixer for that comparison. Nine simultaneous incoming tracks with 138-byte payloads require about 497 kbps before packet headers. The SFU seeds the shared voice-only downlink with 80 kbps per possible remote track, up to eleven tracks. Single-track clients start at 300 kbps.

The mixer resets its delay estimate after a large sequence discontinuity or a prolonged gap. A synthetic unit test covers returning from a 120 ms jitter target to 20 ms with two consecutive stable voice packets. Shared audio retains a minimum of 40 ms. These are buffer targets. Slow uplinks, real loss, sustained congestion, microphone capture and speaker latency require separate tests.

## Combined media

The initial WebRTC pacer rate now matches the GCC estimate. The default rtc 0.21 pacer starts at 1 Mbps and receives updates only when the estimate changes. Its queue previously allowed 4,096 packets to accumulate across audio and video. Relay limits it to 192 packets. Video peers start at 1.1 Mbps on external interfaces. The previous 12 Mbps loopback starting rate and video ceiling increased to 18 Mbps for paired Full HD. Only loopback sockets without ICE servers start at the ceiling. GCC continues to adapt. The desktop samples the bandwidth estimate every 250 ms during video calls. Full peer reports run separately every three seconds so they do not hold up outgoing voice.

The following short Windows loopback runs used the release profile with `CARGO_PROFILE_RELEASE_LTO=false`. All media stayed on one host. In two ten-second runs of the 20-client voice workload the median time to first mixed audio was 39.7 and 32.8 ms, compared with 59.4 ms in a baseline run before the playout and pacing changes. Each run forwarded 90,000 packets without an SFU drop or a late or missing frame at the mixers. Rebuffer frames across all tracks went from 270 to 0 and 88. In a separate continuous stream, 20 synthetic Opus pulses took 45.9 ms at the median and 47.4 ms at p95 from encoder input to local mix.

With a real camera, an animated Windows test window and synthetic voice, the receiver delivered 59.8 window frames and 20.0 camera frames per second to the UI over six seconds. The camera advertised up to 30 FPS in HD. Startup including preview and subscription took 630 ms for the window and 1,085 ms for the camera. The first voice sample arrived after 41.9 ms. The SFU forwarded all 2,465 packets. The mixer reported zero missing, late or rebuffered frames. No images were saved. UI delivery excludes physical display latency.

The [timestamped video probe](video.md) used one synthetic publisher, two receivers and three concurrent Opus feeds. Both receivers decoded every published frame. Each six-second run received 1,800 voice packets with zero SFU drops. The table reports the slower receiver for each percentile. Setup includes transport and device preparation and is excluded from frame timing.

| Encoder and decoder | Setup | Decoded FPS | Median | p95 | Maximum |
| --- | ---: | ---: | ---: | ---: | ---: |
| Vulkan Video 720p | 263 ms | 60.0 | 3 ms | 4 ms | 20 ms |
| Vulkan Video 1080p | 255 ms | 60.0 | 7 ms | 8 ms | 22 ms |
| OpenH264 720p | 17 ms | 59.8 | 5 ms | 7 ms | 14 ms |
| OpenH264 1080p | 19 ms | 59.8 | 11 ms | 15 ms | 25 ms |

The synthetic pattern has low spatial complexity. Physical devices, actual game content, competing GPU workloads, internet links and display timing can change these results. No visual quality equivalence or latency guarantee follows from this probe.

## Camera cadence follow-up

The [camera probe](video.md) used a 1280 × 720 MJPEG device advertising 30 FPS on the same Windows host. Media Foundation returned a median frame interval of 32 ms and a p95 near 48 ms. At a 30 FPS target, applying another deadline to these irregular callbacks reduced the measured capture rate to 28.28 FPS. Following the negotiated sensor rate raised it to 29.85 FPS with no queue drops. Capture to converted RGBA took 2.74 ms at p95 after the read. JPEG conversion averaged 2.36 ms in the standalone probe.

The earlier 20 FPS result did not recur in this session. In the 60 FPS sharing profile the camera was already delivering 29.8 FPS before the pacing correction. That profile used a shorter deadline, so the 30 FPS pacing issue alone cannot explain the earlier result. The original test did not measure the sensor clock.

After the correction, two 15-second local WebRTC tests delivered 29.8 and 29.9 camera FPS alongside 59.9 and 59.8 animated window FPS to the receiving UI with synthetic voice. Camera UI frame intervals were 32.1 ms at the median, 48.0–48.1 ms at p95 and 51.7 ms at maximum. The SFU forwarded all 14,955 packets. The mixer reported zero late, missing and rebuffered frames. The capture path preserves resolution and encoder settings without duplicating frames or changing exposure.

## Simultaneous Full HD

The [Full HD probe](video.md) ran on one Windows host in release mode with LTO disabled. Two clients connected to the local SFU. One published a 1920 × 1080 MJPEG camera, a borderless 1920 × 1080 WPF window and synthetic Opus voice. Vulkan Video handled H.264 encoding and decoding. Each sample started once both streams reached the receiver and ran for 30 seconds. Every decoded frame delivered to the UI during the samples measured 1920 × 1080.

| Window workload | Camera FPS | Screen FPS | Screen interval p95 | Longest screen interval | SFU forwards |
| --- | ---: | ---: | ---: | ---: | ---: |
| Seven moving bars | 29.8 | 59.4 | 19.2 ms | 54.1 ms | 21,111 |
| Bars, scrolling text and 260 shapes | 29.8 | 58.9 | 20.4 ms | 51.0 ms | 45,338 |
| Same scrolling workload with adjusted 60 Hz timing | 29.8 | 59.9 | 19.6 ms | 34.5 ms | 45,666 |

In the final run the receiver delivered 895 camera and 1,797 window frames. The camera interval was 32.2 ms at the median, 48.1 ms at p95 and 51.5 ms at maximum. Mean payload rates across 29 full sender reports were 4.20 Mbps for the camera and 9.18 Mbps for the window. Mean encode times were 3.17 ms and 2.69 ms respectively. None of the three runs recorded SFU drops, late or missing voice frames, or mixer rebuffering.

The intervals describe spacing between UI events. They exclude physical display timing. These short tests check resolution and continuity. They do not establish visual fidelity relative to the source, internet performance or sustained behavior during gameplay.
