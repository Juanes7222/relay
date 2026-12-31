# Windows desktop releases

Relay Desktop uses a per-user Windows installer and a signed HTTPS feed. The installer controls the channel. Both channels install under `%LOCALAPPDATA%\RelayDesktop`, while Relay's databases and saved credentials use their existing profile directories. Experimental installs use a separate profile.

## Publishing from GitHub Actions

1. Create a protected GitHub Actions environment named `desktop-release`. Restrict deployment to `desktop-v*` tags and control who can create those tags.
2. Generate an Ed25519 PKCS#8 PEM key in a private directory outside the repository with `openssl genpkey -algorithm ED25519 -out relay-update-key.pem`. Store the private key in the environment secret `RELAY_UPDATE_SIGNING_KEY`. Set `RELAY_UPDATE_PUBLIC_KEY` to the raw 32-byte public key as 64 hexadecimal characters. `openssl pkey -in relay-update-key.pem -pubout -outform DER -out relay-update-public.der` writes the Ed25519 public key in the last 32 bytes. Keep a secure backup of the key and keep it separate from Relay server credentials.
3. Set the workspace Cargo version and update the lockfile before pushing `desktop-v<version>`. A release version goes to `stable` and a prerelease version goes to `experimental`. The workflow builds and tests the Windows binary, builds the Inno Setup installer, signs the update manifest, and publishes the assets. The `desktop-stable` and `desktop-experimental` release tags serve the channel manifests as mutable assets. The repository and release assets must be accessible without signing in, and the channel releases must allow asset replacement.

Download `RelayDesktopSetup.exe` from the versioned release for initial installation. `relay-desktop.exe` is the full update payload. The Ed25519 manifest signs the release version, channel, target, HTTPS URL, length, SHA-256 hash and expiration. Authenticode is a separate signature for Windows publisher trust. Where a code-signing certificate is available, sign the executable before generating the manifest and sign the installer before distribution.

Build the Windows x64 release executable with `./packaging/windows/build-desktop.ps1` from the repository root. The script links the MSVC runtime statically and checks the executable's imports before packaging. Both installer and update builds use this script. Windows N editions need the Media Feature Pack for the Windows media APIs Relay imports. [Microsoft Media Feature Pack](https://support.microsoft.com/en-us/windows/media-feature-pack-for-windows-n-8622b390-4ce6-43c9-9b42-549e5328e407)

The manifest expires after 90 days. Publish a new patch release or refresh the manifest for the exact same published package before it expires. For a refresh, run `packaging/windows/sign_update.py` with the same version, channel, URL and verified package, then replace only the channel's `manifest.json`. To use a different HTTPS host, build with `RELAY_UPDATE_FEED`, `RELAY_UPDATE_PUBLIC_KEY` and `RELAY_UPDATE_CHANNEL`; serve the signed manifest and package there. Replacing the embedded signing key requires distributing a new trusted installer.

## Bundled video importer

The Windows x64 executable embeds a gzip archive of a restricted LGPL FFmpeg 8.1.4 command-line build. Only video import runs it. The installer copies the [notices and build recipe](../apps/desktop/assets/ffmpeg) into `licenses/ffmpeg`. Ship the matching source archive and notices with each release, including mirrors and single-file update downloads. The release workflow downloads the upstream archive and verifies its SHA-256 before publication. Clients do not fetch this archive.

To update FFmpeg, verify the new upstream archive and its signature against the [FFmpeg release key](https://ffmpeg.org/download.html), then update the version and source SHA-256 in the recipe, notice and release job. Run `bash apps/desktop/assets/ffmpeg/rebuild.sh` on Linux with MinGW-w64 and NASM. Review the resulting codec list, license and imported DLLs. Refresh the matching license files and pin the printed executable SHA-256 in `model/thumbnail/input.rs`. The Rust test `bundled_video_import` exercises this build with a short silent H.264 test pattern. A full developer FFmpeg on PATH is only needed to generate additional fixtures in `cargo test -p relay-desktop --locked import_local_video_formats -- --ignored`.

See the [identity performance report](identity-performance.md) for the release benchmark and its scope.

## Configure the server origin

Set the GitHub Actions environment variable `RELAY_DESKTOP_SERVER_URL` in `desktop-release` to publish an installer and standalone executable configured for the same server. Use a public HTTPS origin such as `https://relay.example.com`. The release workflow embeds the origin in the executable and includes it in `relay-server-url.txt` in the installer. Upgrades preserve the existing file. The embedded origin takes precedence at launch unless the process environment overrides it.

Operators can provision a generic installer for a specific server from PowerShell.

```powershell
.\RelayDesktopSetup.exe /SERVERURL=https://relay.example.com
```

This parameter sets or replaces the installed address. The configured origin is public and is also the default for remote voice signaling.

To embed an origin in a Windows executable for a specific deployment, set `RELAY_DESKTOP_SERVER_URL` before building from the repository root.

```powershell
$env:RELAY_DESKTOP_SERVER_URL = 'https://relay.example.com'
./packaging/windows/build-desktop.ps1
```

The resulting executable uses the embedded origin ahead of the installer file, including on upgraded installations. The process environment variable can override either source at launch. A generic build without a configured origin opens manual server setup.

## Validate the installer before publishing

Run [Windows installer validation](../.github/workflows/windows-installer-validation.yml) from Actions. One Windows runner compiles two desktop versions and builds their Inno Setup installers. A separate fresh Windows runner installs and launches the desktop, upgrades it, interrupts the HTTPS download, blocks executable replacement with a Windows file lock, retries the staged update offline, and reinstalls after simulated executable damage. The drill checks the Start menu shortcut, installed file hashes, and retention of the server address and a saved SQLite preference. It uses a disposable Ed25519 test key and a localhost TLS certificate. The lab script uses the current user's certificate store by default. The hosted workflow uses the disposable machine's certificate store for unattended trust. The drill removes the certificate when it finishes.

To repeat the drill in a clean Windows x64 lab with an interactive desktop, use PowerShell 7, Python 3.11 or later, OpenSSL 3, the [workspace build prerequisites](../README.md), and Inno Setup 6.7.1. The prepare script builds the checked-out commit in a separate directory. Use fresh paths and a Windows profile without an experimental Relay install.

```powershell
./packaging/windows/validation/prepare.ps1 -Compiler 'C:\Tools\Inno Setup 6\ISCC.exe' -Fixtures target/installer-fixtures -BuildDirectory target/installer-build
./packaging/windows/validation/exercise.ps1 -Fixtures target/installer-fixtures -Work target/installer-drill
```

## Production credentials and access

| Release check | What the operator provisions |
| --- | --- |
| Publish the official update feed | The repository owner configures the `desktop-release` environment and protects release tags. Set `RELAY_UPDATE_PUBLIC_KEY` and provision the matching Ed25519 PKCS#8 PEM private key as `RELAY_UPDATE_SIGNING_KEY`. GitHub Actions supplies the repository publication token. A self-hosted feed also needs deployment access and a trusted HTTPS certificate. |
| Verify the Windows publisher | Provision a trusted Authenticode signing identity and access to its private key, certificate store, hardware token, or signing service. Sign the application before hashing it into the update manifest. Sign the installer before distribution and verify both signatures on a clean end-user Windows image. |

Verify signing and the official feed separately from the disposable installer drill. The installer workflow publishes from a `desktop-v*` tag. The validation workflow exercises local test packages using loopback HTTPS.

## Shutdown and recovery

Relay stops background updates when a call starts and retries when the call ends. A shutdown requested while in a call defers the installation. Once Relay has finished a normal quit outside a call, its helper acquires the installation lock, rechecks the signature and package, and replaces only the executable. An incomplete download or failed replacement leaves the installed executable usable. Keep database migrations compatible with the previous release whenever feasible. If a release launches but fails after migrating local data, ship a newer fixed version or restore compatible data before reinstalling an older release.
