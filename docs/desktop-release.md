# Windows desktop releases

Relay Desktop uses a per-user Windows installer and a signed HTTPS feed. The installer controls the channel. Both channels install under `%LOCALAPPDATA%\RelayDesktop`, while Relay's databases and saved credentials use their existing profile directories. Experimental installs use a separate profile.

## Publishing from GitHub Actions

1. Create a protected GitHub Actions environment named `desktop-release`. Restrict deployment to `desktop-v*` tags and control who can create those tags.
2. Generate an Ed25519 PKCS#8 PEM key in a private directory outside the repository with `openssl genpkey -algorithm ED25519 -out relay-update-key.pem`. Store the private key in the environment secret `RELAY_UPDATE_SIGNING_KEY`. Set `RELAY_UPDATE_PUBLIC_KEY` to the raw 32-byte public key as 64 hexadecimal characters. `openssl pkey -in relay-update-key.pem -pubout -outform DER -out relay-update-public.der` writes the Ed25519 public key in the last 32 bytes. Keep a secure backup of the key and keep it separate from Relay server credentials.
3. Set the workspace Cargo version and update the lockfile before pushing `desktop-v<version>`. A release version goes to `stable` and a prerelease version goes to `experimental`. The workflow builds and tests the Windows binary, builds the Inno Setup installer, signs the update manifest, and publishes the assets. The `desktop-stable` and `desktop-experimental` release tags serve the channel manifests as mutable assets. The repository and release assets must be accessible without signing in, and the channel releases must allow asset replacement.

Download `RelayDesktopSetup.exe` from the versioned release for initial installation. `relay-desktop.exe` is the full update payload. The Ed25519 manifest signs the release version, channel, target, HTTPS URL, length, SHA-256 hash and expiration. Authenticode is a separate signature for Windows publisher trust. Where a code-signing certificate is available, sign the executable before generating the manifest and sign the installer before distribution.

The manifest expires after 90 days. Publish a new patch release or refresh the manifest for the exact same published package before it expires. For a refresh, run `packaging/windows/sign_update.py` with the same version, channel, URL and verified package, then replace only the channel's `manifest.json`. To use a different HTTPS host, build with `RELAY_UPDATE_FEED`, `RELAY_UPDATE_PUBLIC_KEY` and `RELAY_UPDATE_CHANNEL`; serve the signed manifest and package there. Replacing the embedded signing key requires distributing a new trusted installer.

## Shutdown and recovery

Relay stops background updates when a call starts and retries when the call ends. A shutdown requested while in a call defers the installation. Once Relay has finished a normal quit outside a call, its helper acquires the installation lock, rechecks the signature and package, and replaces only the executable. An incomplete download or failed replacement leaves the installed executable usable. Keep database migrations compatible with the previous release whenever feasible. If a release launches but fails after migrating local data, ship a newer fixed version or restore compatible data before reinstalling an older release.
