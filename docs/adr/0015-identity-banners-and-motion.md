# 0015 Identity banners and motion

Status **Accepted**

## Context

[ADR 0013](0013-identity-pictures.md) keeps picture IDs independent of chat traffic. A large roster may show one avatar many times. Decoding a video per instance or transferring every member's animation on login would compete with calls. Animated files can also expand far beyond their file size.

## Decision

Extend the two atomic identity PATCH requests with an independent versioned banner and separate optional motion per slot. Retain the existing 128 × 128 RGBA8 picture poster and add a 540 × 180 RGBA8 banner poster. Each slot has its own UUID. A changed poster always replaces or removes its associated motion. Both slots inherit the original visibility rules. The shared profile endpoint supplies the current poster IDs, while directory lookups stay minimal.

The uploader selects a local file. Relay crops locally and discards audio, metadata and the original file. Native image import supports PNG, APNG, JPEG, GIF and WebP. Video import uses a separate FFmpeg process with a seekable inherited file descriptor, restricted protocols and demuxers, limited output and a deadline. The server and viewers never execute a video decoder on uploaded content.

Each optional loop is one zlib stream of 2 to 30 tightly packed RGBA8 frames sampled at 100 ms. Portraits and icons use 96 × 96 pixels, banners use 240 × 80. Validate the whole stream with bounded output on write and read. This trades bandwidth for deterministic allocation and fewer codecs in the network-facing path. At most four uploads are admitted at once and two can validate motion concurrently. A full uncompressed banner loop is 2,304,000 bytes. Both slots fit under a 6 MiB JSON request limit including Base64.

Display the poster by default. Fetch motion independently after sustained hover or on a visible direct profile. Each widget tracks its own playback time. Share decoded frames in a six-entry session cache with at most two pending requests and a failure cooldown. Offscreen widgets stop scheduling redraws. Hidden, minimized and unfocused windows and reduced motion use posters. The cache is bounded independently of open editor drafts and renderer resources.

## Consequences

Apply the additive migration and proxy limit before rollout. Historical clients can still request square posters. New clients can fall back to the old poster route. Rolling the binary back leaves new columns intact. A prior server version cannot maintain motion when replacing a square image, so keep newer clients off the older API during rollback and clear obsolete loops before upgrading again.

Windows x64 embeds a compressed, network-disabled FFmpeg executable in the desktop binary so the single-file updater also delivers codec fixes. Each import checks the decompressed SHA-256 and writes the executable to a unique temporary directory, removed after the child exits. The importer never searches PATH on this target. A system policy that blocks execution from temporary storage will prevent video import. Other development targets use FFmpeg on PATH. Image import, playback and the service have no FFmpeg requirement. Animations are previews, not archival video. No external URL is fetched and a new crop after saving requires reselecting the original file.
