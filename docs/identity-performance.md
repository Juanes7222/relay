# Desktop identity animation measurements

## Playback

Windows 11 Home build 26300, Ryzen 5 7600X (6 cores, 12 logical processors), release test binary, Iced Tiny Skia, 1280 × 800 at 100% scale. Each row used a fresh process, one second of warm-up and eight seconds of measurement. These are local observations from one run per scenario.

| Animated members | Interaction | Machine CPU | Peak sampled working set | Private memory at end | Loops decoded | Peak cached loops | Frames painted | p95 work per redraw |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 10 | Idle | Below resolution | 40.0 MiB | 17.5 MiB | 0 | 0 | 0 | 0.50 ms |
| 64 | Idle | Below resolution | 42.6 MiB | 22.1 MiB | 0 | 0 | 0 | 0.68 ms |
| 200 | Idle | Below resolution | 52.7 MiB | 31.9 MiB | 0 | 0 | 0 | 1.45 ms |
| 64 | Hover one portrait | 0.098% | 44.0 MiB | 23.3 MiB | 1 | 1 | 80 | 1.24 ms |
| 64 | Profile portrait and banner | 0.228% | 46.5 MiB | 25.6 MiB | 2 | 2 | 80 | 1.92 ms |
| 64 | Profile plus another hovered portrait | 0.244% | 47.4 MiB | 26.7 MiB | 3 | 3 | 80 | 2.47 ms |
| 64 | Switch profile every 500 ms | 0.439% | 52.6 MiB | 31.1 MiB | 32 | 6 | 95 | 14.30 ms |
| 64 | Profile with reduced motion | Below resolution | 42.7 MiB | 22.1 MiB | 0 | 0 | 0 | 0.65 ms |
| 200 | Profile plus another hovered portrait | 0.228% | 57.7 MiB | 37.1 MiB | 3 | 3 | 80 | 3.30 ms |

At 200 members the three active animations added about 5 MiB to the working set. Growing the roster increased poster memory. Each 128 × 128 RGBA poster needs 64 KiB before renderer overhead. The 190 extra posters alone account for 11.9 MiB. Changing profiles often cost the most CPU because it repeatedly decoded new loops. The cache stayed within six entries. The small CPU difference between 64 and 200 members with three animations is within one process CPU time tick.

### Scope and reproduction

From the repository root, run `./packaging/windows/measure-identity.ps1 -Seconds 8` in PowerShell 7. The script builds the release benchmark, validates the requested playback scenarios and writes `target/identity-performance.csv`. Each row measures Windows process CPU time divided by wall time and 12 logical processors on this machine. The counter advanced in roughly 15.6 ms increments. A zero delta cannot resolve small amounts of work. The script samples the working set every 50 ms and can miss brief peaks.

The [benchmark](../apps/desktop/src/model/identity/benchmark.rs) runs the desktop chat view, layout, widget events, changed-region calculation and software rasterization offscreen. Each simulated member has its own poster and animation ID. The chat contains up to 20 messages. Each opened profile has a banner. The fixture uses 30-frame synthetic loops at 10 fps with the production encoder and decoder. Decode counts include warm-up. Frame counts and timings exclude it. The benchmark honors requested redraws and wakes at least every two seconds in idle mode. Idle redraws produced no changed pixels.

The benchmark supplies the encoded data locally and performs decoding synchronously. It rebuilds the view on each redraw. The normal client can reuse views and offload decoding. This process includes the test harness and fixtures. It excludes a live server, network, native window presentation, voice and video calls. The results describe this rendering workload only. A 200-member list plays at most the active items in these scenarios.

## Local video import

The embedded FFmpeg 8.1.4 archive is 1,804,844 bytes. Only an uploader importing a video starts the decoder. Playback uses Relay's preprocessed frames.

Five release imports of a silent 3-second 1920 × 1080 H.264 test pattern at 30 fps (2,396,948 bytes) returned 30 frames each. The median was **669 ms** (629–672 ms) from file open through extraction, validation, decoding and cleanup, before cropping or uploading. In five separate runs of the same worker with the import arguments and seekable input, the median worker peak working set was **35.3 MiB** and median process CPU time was **421.9 ms**. These worker measurements exclude the parent process. Different codecs, endpoint protection and disk performance can change the timings.

To repeat the integrated import measurement with a local file, set `$env:RELAY_BENCH_CLIP` to its absolute path and run `cargo test --release -p relay-desktop --locked video_import_cost -- --ignored --nocapture`. The local fixture was generated with a developer encoder using `ffmpeg -f lavfi -i testsrc2=size=1920x1080:rate=30 -t 3 -an -c:v libx264 -preset fast -pix_fmt yuv420p -map_metadata -1 1080p.mp4`.
