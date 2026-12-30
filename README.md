# Relay

Relay is a self-hosted desktop communication project. It includes a native Iced client for communities, real-time text, group voice, camera video, and screen sharing, with an invitation-based control server and a WebRTC SFU. The [product specification](Proyecto_Relay.md) defines the full application. The [foundation ADR](docs/adr/0001-development-foundation.md) records the initial boundaries.

## Prerequisites

- Windows x64 with Git, [rustup](https://rustup.rs/), and [Visual Studio Build Tools](https://visualstudio.microsoft.com/downloads/) with the **Desktop development with C++** workload and a Windows SDK. Cargo uses the MSVC linker and C compiler.
- CMake on `PATH` to build bundled libopus.
- Docker Desktop in Linux container mode with Docker Compose v2 for PostgreSQL.
- [Buf 1.76.0](https://github.com/bufbuild/buf/releases/tag/v1.76.0) and [cargo-deny 0.22.3](https://github.com/EmbarkStudios/cargo-deny/releases/tag/0.22.3) on `PATH` to run the schema and dependency checks locally.

Run the following from the repository root in PowerShell. Rustup uses the pinned Rust version and installs Clippy and rustfmt from [rust-toolchain.toml](rust-toolchain.toml). Cargo builds bundled SQLite and uses a vendored `protoc`.

```powershell
rustup show
cargo build --workspace --locked
```

The Linux CI build uses a C toolchain, CMake, `libasound2-dev`, `libxkbcommon-dev`, and `libxkbcommon-x11-0` on Ubuntu. Launching the desktop on Linux requires an X11 or XWayland session.

## Run locally

For deployment, monitoring, backups and upgrades, see the [self-hosting runbook](docs/operations.md).
For a two-user login and text chat trial with a Render backend and Supabase PostgreSQL, see the [pilot runbook](docs/render.md).
The [Phase 6 validation report](docs/phase-6.md) lists the tested paths and remaining release gates.

### Control server

Start Docker Desktop, then run the following in PowerShell. The setup creates a random local password once and reuses it on subsequent runs. Restrict access to `.secrets/` to your local account.

```powershell
New-Item -ItemType Directory -Force .secrets | Out-Null
if (!(Test-Path -LiteralPath .secrets/postgres-password)) {
    $bytes = New-Object byte[] 32
    $rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    try { $rng.GetBytes($bytes) } finally { $rng.Dispose() }
    $password = [BitConverter]::ToString($bytes).Replace('-', '').ToLowerInvariant()
    [IO.File]::WriteAllText((Join-Path (Get-Location) '.secrets/postgres-password'), $password)
}

$env:RELAY_POSTGRES_PORT = '55432'
docker compose up -d --wait postgres
$env:PGPASSWORD = (Get-Content -Raw -LiteralPath .secrets/postgres-password).Trim()
$env:RELAY_DATABASE_URL = "postgres://relay@127.0.0.1:$($env:RELAY_POSTGRES_PORT)/relay?sslmode=disable"
cargo run --locked -p relay-server
```

In another terminal, both requests should return HTTP 204 after startup.

```powershell
curl.exe -i http://127.0.0.1:8080/health/live
curl.exe -i http://127.0.0.1:8080/health/ready
```

The server applies embedded migrations before serving requests. Readiness returns HTTP 503 if PostgreSQL becomes unavailable. The HTTP service defaults to `127.0.0.1:8080`. Set `RELAY_SERVER_PORT` to override `PORT` and the default port, and `RUST_LOG` to change tracing filters. Connections to PostgreSQL outside loopback require full certificate verification. See the [control backend guide](docs/backend.md) to issue an invitation, create an account and community, and configure HTTPS and media authorization.

Use the [federated identity guide](docs/federated-identity.md) to configure Discord, Google, Steam or OpenID Connect per instance and migrate existing accounts to passwordless sign-in.

Stop the server with Ctrl+C and the database with `docker compose down`. The named PostgreSQL volume persists across restarts. PostgreSQL reads its password file when it initializes the volume. If the password file is lost, restore the matching password or recreate the disposable database after backing up any data you need. Clear `PGPASSWORD` from the shell with `Remove-Item Env:PGPASSWORD` when finished.

### Desktop

```powershell
cargo run --locked -p relay-desktop
```

Start the control server first. Enable the SFU for group calls. See the [desktop guide](docs/desktop.md) for sign-in, private communities, offline text, calls, Windows integrations, and local data.

### Direct calls over LAN or VPN

On both desktops, sign in to the same Relay instance, right-click the same voice channel, and choose **Join direct (LAN/VPN)**. The two clients exchange audio, camera video, and screen sharing directly over WebRTC. The control server authorizes and signals the call. See the [voice guide](docs/voice.md#direct-calls-over-lan-or-vpn) for connection requirements.

### Group voice

The SFU and headless voice client run independently of the desktop. Account-based rooms use the control server for admission. See the [voice guide](docs/voice.md) for authenticated setup, devices, ICE and TURN, and the standalone synthetic tests.

### Video and screen sharing

Join an authorized voice room and open **Capture sources**. The desktop offers local camera, display, and window previews on Windows, with optional system or application sound for screen shares. See the [video guide](docs/video.md) for setup, hardware compatibility, and verification.

### Text chat

See the [real-time text guide](docs/realtime.md) to run the headless chat client, connect to the authenticated WebSocket API, and verify history and reconnect behavior.

## Checks

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
buf format --diff --exit-code
buf lint
cargo deny --locked check
```

With PostgreSQL running, set `RELAY_DATABASE_URL` to a disposable database as described in the [control backend guide](docs/backend.md). Run the database-backed suite:

```powershell
cargo test --locked -p relay-server -- --include-ignored
```

After the initial schema is committed to `main`, check changes against that revision. See the [protocol notes](crates/protocol/README.md) for compatibility rules.

```powershell
$baseline = Join-Path ([IO.Path]::GetTempPath()) "relay-proto-$([Guid]::NewGuid()).tar"
git archive --format=tar --output="$baseline" main buf.yaml crates/protocol/proto
buf breaking --against "$baseline"
```

Keep `Cargo.lock` in version control. Use `cargo update -p <crate>` for targeted dependency updates and rerun the checks. Create new timestamped SQL migrations in the directory for the database you are changing. Applied migrations are immutable. Qualify PostgreSQL application objects with `relay.` to keep them distinct from SQLx migration history in `public`. Use `cargo build --workspace --release --locked` for optimized builds.
