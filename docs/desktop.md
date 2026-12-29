# Desktop client

Relay Desktop connects to the same control server, real-time text endpoint, and SFU as the headless clients. The server operator must issue the first registration invitation. Community owners and administrators can issue subsequent community invitations from the application.

## Start and connect

1. Start PostgreSQL and the control server using the [local setup](../README.md#control-server). For voice, enable the private authorizer and start the SFU using the [voice setup](voice.md#join-an-authenticated-room).
2. Run `cargo run --locked -p relay-desktop` from the workspace root. For longer sessions and performance measurements, run `cargo run --release --locked -p relay-desktop`.
3. If your operator configured the desktop server, sign in or choose **Register with invite** right away. For manual self-hosted setup, enter an origin under **Server address**, such as `http://127.0.0.1:8080` for local development or `https://relay.example.com` for a remote server.
4. For standard loopback ports, the desktop defaults to `ws://127.0.0.1:8081` for voice. For a remote origin, it defaults to WSS on the control origin. In manual setup, select **+ Voice server** to enter a separate WebSocket origin if your SFU uses a different host or port. Hiding this field preserves its value. Clear it to restore automatic selection. Enter origins without endpoint paths. A same-origin reverse proxy must route `/api/v1/` (including `/api/v1/realtime`) to control and `/voice/` to the SFU. Follow the [voice guide](voice.md#network-configuration) for proxy headers, ICE and TURN.

The desktop reads `RELAY_DESKTOP_SERVER_URL` from its process environment first. Without the variable, it reads `relay-server-url.txt` beside the executable if the installer created it. Either source opens sign-in without server fields. Remove both sources to return to manual setup. Restart Relay to pick up changes. If a configured server differs from the origin of a saved session, sign in to the configured server with the appropriate account. See the [installer configuration guide](desktop-release.md#configure-the-server-origin).

Plain HTTP and WS are limited to loopback. Configure public endpoints with trusted TLS certificates. The server's HTTP or media-node credential never belongs in the desktop. A remembered Windows session uses Credential Manager. On other platforms the application requires sign-in after exit.

## Windows updates

Install Relay Desktop with the Windows installer for your release channel. Relay checks for signed updates in the background and shows their status under **Preferences → Appearance & window → Updates**. Relay defers downloads during calls. When an update is ready, leave the call and quit Relay to install it. If **Close to the system tray** is enabled, choose **Quit Relay** from the tray menu. Hiding the window keeps Relay running. Open Relay again to use the new version.

The experimental installer uses its own local profile. Development builds launched with `cargo run` do not manage installed copies. See the [Windows release guide](desktop-release.md) for publishing updates.

## Sign in and manage connected accounts

- On Windows, clear **Keep me signed in** before continuing if you only want to stay signed in until you quit Relay.
- Choose **Continue with** Google, Discord, Steam, or another enabled provider. Authorize in the system browser on the same device. Relay signs you in automatically and creates an account on your first sign-in if the server allows open registration. For an invitation-only server, choose **Register with invite** and enter the invitation before continuing. Use **Cancel** to end an unfinished attempt or **Open browser** if the browser did not open.
- Use **Use an existing password** to sign in to a legacy account. Then open **Sessions** and use **Connect another account** to link another sign-in method while preserving your Relay identity. Relay may ask for recent verification with a linked provider or your existing password before changing authentication methods.
- Check **Connect for profile integration only** when linking an account that should have no sign-in authority. Use **Import external profile** to collect selected provider-supported fields, and choose explicitly whether to apply them to the Relay profile. Use the visibility checkbox to share the association with people in shared communities.
- Right-click a member and choose **View profile** to see the external accounts they have shared.

Provider availability depends on the [instance configuration](federated-identity.md). Start a new attempt after an expired or denied callback. Use another enabled sign-in method if a provider is temporarily unavailable.

## Community and chat

- Choose a community in the sidebar to switch its text and voice channels.
- In **Community settings**, use **Overview** to create a community or redeem an invitation to a private one. Owners can mark a community public under **Visibility**. Publishing revokes unused invitations. Use **Discover** to search by public community name and join. **Channels** lets managers edit channel access. **Members** contains the directory and invitation controls for private communities. Owners can change member and administrator roles.
- In **Discover**, enter a person's exact Relay username to send a friend request. The recipient can accept or decline it from the same page. Friendships are scoped to the current instance.
- Open a text channel to see recent messages. Use **Load older messages** for previous pages. Your messages appear on the right in warm bubbles. Other members appear on the left with names colored to match their avatars. Messages by the same author within five minutes are grouped together. Times use the local UTC offset at application startup.
- Press **Ctrl+F** or select the magnifier to filter loaded history by author or message text. Use `from:username` for an exact author match. Press **Escape** to close search and return to the composer at the latest message. While reading earlier messages, select **Jump to latest** to resume following the conversation. Use the people icon to toggle the member list. **In this channel** counts users with an active text subscription. Other members can be active elsewhere.
- Hover over a message to reveal **Copy message**, or a member in the people list to reveal **View profile**. These shortcuts stay available with **Reduce motion** enabled.
- Right-click a message to copy its text or username or find messages from that author. Right-click a channel to open it, copy its name or edit it if your role permits. Right-click a member to copy their name or find their messages in the open channel. Press **Escape** or click outside a menu to dismiss it.
- If a connection drops, the client labels the view as offline and shows previously cached messages. **Queue** saves a draft for delivery when the connection and channel access are restored. Pending sends have a stable idempotency key. Failed items can be retried or discarded. If a channel disappears, its failed drafts can be discarded in **Preferences**.
- Open **Sessions** to see the current session and revoke other sessions. **Sign out** removes the local saved session and its cache and pending messages, then attempts server revocation. If the server was unreachable, use another signed-in session to revoke the old one.

Text stays local until authentication and channel visibility are revalidated. A restored catalog can be stale while offline. The cache keeps at most 180 messages per channel and 3,000 per account. The application renders a bounded window of 160 message rows and limits the durable outbox to 100 messages. SQLite stores message and draft text in the OS-local application data directory. Use an OS account with appropriate file permissions and storage protection. Set `RELAY_DATA_DIR` to a separate absolute directory for testing. The directory also scopes the Windows credential target.

## Calls and preferences

- Click a voice channel to join. The call starts with the microphone closed. Use **Enable mic** to start capture for the current call. **Mic off** closes capture. **Mute** blocks transmission, and **Deafen** silences playback and blocks transmission. The red phone icon ends the call. Hover over an icon for its label.
- The room briefly shows who joined or left. Speaking keeps everyone in place. **Reduce motion** keeps the same indicators and notices without transitions.
- Open **Capture sources** in the voice room to preview and share a camera, display, or window. Use **Watch** for a remote stream. The call bar shows active local video and provides stop controls. The [video guide](video.md) covers quality profiles, audio scope, and supported hardware.
- The call controls stay available while you read or send text. With the Relay window focused, use **Ctrl+Shift+M** to toggle mute or **Ctrl+Shift+D** to toggle deafen. Selecting a different voice channel switches the call. Click the room name in the call bar to return to the participants. The green ring and waveform indicate active speech. The waveform shows activity, not loudness. Your card shows the microphone input level when capture is on. Each remote participant has a separate volume slider. Right-click a participant in the room or either sidebar to adjust their volume or mute them locally. Right-click the audio controls for microphone, Push-to-Talk and device settings. The activity icon toggles connection diagnostics.
- In **Preferences → Audio & shortcuts**, select a microphone and playback device, or choose **Off** for either direction. **Current system output** pins the initially selected device. **Follow system output** opts into following system changes. A missing pinned device is retried without opening another device. Noise suppression is on by default and acoustic echo cancellation is opt-in.
- Windows Push-to-Talk registers the chosen shortcut globally. The default is F8. A conflicting shortcut produces an error and microphone transmission remains gated while Push-to-Talk is enabled. Reconnect resets the held-key state.
- In **Preferences → Appearance & window**, enable **Close to the system tray** to keep connections open when closing the window. Use the Relay tray icon to restore it or its menu to quit. Windows notifications are opt-in, rate-limited, and report new activity in the open channel while Relay is hidden. They omit sender and message content.
- Use the gear beside your profile to open **Preferences**. Under **Appearance & window**, preview the Dawn and Dusk palettes or enable **Reduce motion** to keep the landscape still and skip hover, logo, community, channel, message, member list, settings, menu and speaking transitions. The two palettes, an interface scale of 85% to 135%, keyboard traversal through text fields, and explicit status labels support different display and input preferences. At narrower widths the chat view keeps a presence count and hides the people column. The keyboard icon in the call bar toggles Push-to-Talk.

## Visual identity

The three tilted strokes of the Relay mark represent a voice signal. The sidebar, window icon and notification area share the mark. Dusk uses graphite (`#1B1B24`) and a darker navigation surface (`#14141D`). Dawn pairs warm white (`#FFFEFD`) with stone (`#F5F3F2`). Apricot (`#FFB878`) marks the primary action. Green indicates a live connection or speaking activity, while coral highlights errors and destructive actions. The client generates avatars locally from account IDs. No profile image service is involved.

Iced draws the mark, landscape and avatars with Canvas. The sign-in and registration screens cache the backdrop and forest as images at the current size, with a budget of roughly 1.2 megapixels per image. The stars, radio beacon and reflections update at most once every 80 ms and pause when the window loses focus, is minimized or goes to the tray. The sidebar landscape stays still. Button arrows and the community selector request frames only during short transitions. The composer uses a paper plane for sending and keeps the explicit **Queue** label offline. Channel changes reveal the new history independently of the composer. While following live chat, up to six recent messages ease into place over 190 ms. Confirmations continue the original send animation. Scrolling back, loading older history and searching do not animate individual messages. The member list slides from the right and can reverse mid-transition. Pages fade in without retaining a snapshot of the previous view.

The bundled icon font is a subset of Lucide Static 1.96.0. Its left side bearings match the glyph bounds so narrow icons stay centered in the same square as wide ones. See the [icon license](../apps/desktop/assets/LICENSE-lucide.txt).

Sign-in buttons use local copies of the [Discord symbol](https://discord.com/branding), [Google G](https://developers.google.com/identity/branding-guidelines) and [Steam icon](https://store.steampowered.com/favicon.ico). These marks belong to their respective owners. Other provider labels use a globe. Relay never downloads icons from the provider directory.

The diagnostics show ICE RTT, route, RTP jitter and loss, current playout delay, local buffer underruns and overruns, and successful signaling resumptions and negotiations. ICE RTT is a transport round trip. Playout delay is the current buffer target.

## Current platform coverage

Windows provides the full tray, global shortcut, toast, and saved session integrations. Linux can build and run under X11 or XWayland with the required native libraries. The Iced release used here has limited native accessibility exposure. Full keyboard control traversal and screen-reader support require follow-up. Background notifications cover the subscribed text channel. The call view uses the SFU roster when available and falls back to known audio sources with older SFUs.
