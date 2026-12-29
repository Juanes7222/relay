# ADR 0012: Windows game overlay

Status: Accepted

## Context

Players want to recognize speakers and optionally see room cameras while playing or while Relay is in the tray. The desktop specification requires supported Windows APIs and keeps the game process outside Relay's integration boundary.

## Decision

Use a layered, click-through Win32 tool window owned by the desktop UI thread. Anchor it to a configured corner of the foreground monitor's work area. Repaint when displayed voice activity, camera frames, or monitor placement changes. Keep direct Win32 calls inside the overlay's platform module. Iced owns settings and call presentation.

Reuse the room roster, local voice activity indicators, and decoded remote camera frames. The overlay can show up to two remote cameras using the existing per-client subscription budget. Manually selected room streams take priority, and a camera watched in both places uses one subscription. The overlay creates no capture sources. Disabling it, leaving the room, or losing the connection removes its window and releases its overlay-only video subscriptions.

## Consequences

The overlay supports games running in a window or in borderless fullscreen. Exclusive fullscreen can cover the overlay. Windows controls layering and click-through behavior. [Windows layered windows](https://learn.microsoft.com/windows/win32/winmsg/window-features)
