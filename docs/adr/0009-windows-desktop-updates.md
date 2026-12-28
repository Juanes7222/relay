# ADR 0009 Windows desktop updates

Status: Accepted

## Context

Relay Desktop is native Iced and Windows is the initial distribution target. A call can outlive the window when the app is hidden in the tray. A Relay control server can be operated independently from whoever distributes the desktop binaries.

## Decision

Distribute a per-user Inno Setup installer for each channel and update the single desktop executable through an HTTPS feed. Embed the feed URL, channel and Ed25519 public key at build time. Use `ring` for Ed25519 signature verification and SHA-256. Sign the manifest bytes that bind the full executable to a version, platform, channel and expiration. Keep release signing independent of the control server.

Run the update check and bounded download outside the UI event handler, defer network activity while a call is active, and hand installation off after a normal quit outside a call. A separate process from the existing executable holds an exclusive installation lock and verifies the package again before replacing the executable on the same volume. Profile data stays outside the executable replacement.

## Consequences

The updater depends on a trusted initial installer and a current signed manifest. Each installation allows one running Relay process. A failed replacement leaves the current binary available, and the next background check can reuse a complete staged package. Changing the trusted key requires distributing a new installer. Recovery after a successfully installed but faulty release is a forward fix or a compatible manual reinstall.
