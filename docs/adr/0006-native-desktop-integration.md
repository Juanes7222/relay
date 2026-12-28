# ADR 0006: Native desktop integration

Status: Accepted

## Context

Relay needs a native client for its existing control, text, and voice services. Desktop presentation must have a separate lifecycle from capture, playback, and media transport. Users need local history and durable message delivery across a control outage or desktop restart.

## Decision

Keep Iced and its event-driven Tiny Skia renderer. Iced owns window state and translates input and task results into UI updates. HTTP and WebSocket clients, a call controller, and a SQLite store run outside view construction. The established voice device worker owns capture, playback, and audio processing. Bounded queues carry commands and events. Generation IDs discard results that arrive after an account or call switch. The call controller captures only after an explicit microphone action and can outlive a window hiding to the notification area.

Use the shared client SDK for control URLs and typed responses alongside the existing real-time client. The control origin is HTTPS for remote use, with a loopback HTTP exception. Audio uses a short-lived channel grant and the existing DTLS-SRTP transport. The SFU advertises rosters only to clients that opt in with `relay-voice-roster: 1`. The new `VoiceRoster` payload uses a previously unused field and contains only room participant IDs. The SFU still authorizes room access and expires leases server-side. Voice activity and playback gain are calculated locally.

Keep account-scoped catalogs, text snapshots, replay cursors, and an outbox in the existing local SQLite database. The control server remains authoritative. Message sends use stable UUIDs and an acknowledgement transaction writes the resulting message while removing the corresponding outbox row. The client waits for an authenticated catalog and a ready text socket before flushing drafts. Visibility loss evicts cached history and stops draft submission for the channel. Save session secrets in Windows Credential Manager. SQLite stores the profile and session metadata necessary to find the credential, with no bearer token.

Windows platform integrations are isolated behind the desktop platform module. The tray handles window restoration and quit, the native hotkey handles Push-to-Talk edges, and native notifications surface opted-in background activity. The call engine has no dependency on these integrations or Iced.

## Consequences

The desktop can exercise the same backend authorization and media paths as the headless tools. The local cache is readable by the operating system account, so protection at rest depends on that profile and disk configuration. Other platforms can use the main desktop workflows when they provide a window and audio backend. Windows-specific integration and accessibility coverage are documented in the [desktop guide](../desktop.md).
