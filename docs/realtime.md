# Real-time text communication

Start PostgreSQL and the control server and create an account using the [backend guide](backend.md). Create a text channel by setting `kind` to `text` in the channel creation request. Invite each participant to the community and obtain a separate session for each account.

Run the headless chat client in each participant's terminal. Set `$account` to the registration or login response for that participant, and `$channel` to the channel creation or detail response.

```powershell
$env:RELAY_SESSION_TOKEN = $account.token
cargo run --locked -p relay-client-sdk --bin relay-chat -- ws://127.0.0.1:8080/api/v1/realtime $channel.id
Remove-Item Env:RELAY_SESSION_TOKEN
```

Type a message to send it. Use `/history` to fetch the latest page, `/history <before>` to fetch an older page, or `/quit` to exit. The same API port provides WebSocket upgrades. A reverse proxy must forward upgrades, preserve the Authorization header, and expose WSS to remote clients. The SDK permits plaintext WebSockets only for loopback. Configure connection and request limits on the proxy as described in the backend guide.

## Protocol

Upgrade `GET /api/v1/realtime` using the same bearer session as the REST API. The connection must send `ClientHello` first. The server selects major 1 from the advertised versions or reports `unsupported_protocol`. There is one binary Protobuf `relay.v1.Envelope` per WebSocket message. The client supplies a printable request ID up to 64 bytes. A command response echoes that ID. Unknown server payloads are ignored by the SDK so new event types can be added in v1.

| Client command | Server response and semantics |
|---|---|
| `SubscribeText` | Returns `TextSubscription` with the starting cursor. Omit `after` to start live at the current head, use zero to replay from the beginning, or resume with the last applied sequence. |
| `UnsubscribeText` | Returns an inactive `TextSubscription`. This ends both message and presence delivery for the channel. |
| `CreateText` | Returns `TextAccepted` only after PostgreSQL commits. Send a UUID `client_message_id`, the channel ID, and up to 4,096 UTF-8 bytes of nonblank text. An identical retry returns the original message. A different body or channel with the same key returns `idempotency_conflict`. |
| `CreateTextReply` | Uses the same acknowledgement and retry rules and adds the sequence of a message in the same channel. Reusing an identifier with a different reply target conflicts. |
| `ReadTextHistory` | Returns `TextHistory` in newest-first order. The optional `before` cursor is exclusive. Pass `next_before` to fetch the next page. Pages cap at 12 messages. |

`TextCreated` events arrive oldest first within each subscribed channel. The envelope ID is the stable message UUID and the envelope cursor is the decimal channel sequence. Live events and history contain the same message identifiers. Merge them by channel and sequence or by message ID. An acknowledgment confirms one send. Advance the live cursor only after applying an ordered event. `TextPresence` carries a full snapshot of unique user IDs with active, authorized subscriptions to that channel. A final disconnect removes the user's presence. Multiple sockets for a user count once.

`RealtimeError` contains a stable code. A fatal error ends the connection. Invalid credentials at upgrade return HTTP 401. A revoked or expired session ends an active socket. If channel access changes, the server drops the subscription and sends `subscription_revoked`. An unavailable or inaccessible channel returns `not_found`. Administrative changes and deletes use the existing control API. A future or invalid cursor yields `invalid_cursor`. If that occurs, discard that local checkpoint and reload from history before resuming live delivery.

## Slash command invocation

Read the channel's available commands from `GET /api/v1/communities/{community}/channels/{channel}/commands`. Send `InvokeSlashCommand` with the channel ID, a client-generated message UUID, the lowercase command name, and its argument. The server replies with `TextAccepted` and publishes the result as `TextCreated`. It returns `command_unavailable` when the command is missing, disabled, or outside the caller's role or channel scope. Invalid input produces `invalid_command_argument` or `invalid_command_sides`.

The channel transaction stores the result and invocation together. Retrying with the same UUID and identical invocation returns the original result, even after a configuration change. Reusing that UUID for a different invocation, channel, or plain message conflicts. Messages retain the v1 text wire format. Clients can use the channel catalog to detect support before sending the new request payload.

## Limits and recovery

A temporary database failure during command processing closes the realtime connection. The SDK reconnects and replays pending commands with their original identifiers. The desktop keeps plain messages in its durable queue until the server acknowledges or rejects them. Submitted slash commands are tracked in memory until the server replies.

The server admits up to 128 realtime sockets, eight per user, and eight subscriptions per socket. It accepts up to 20 commands per second per socket with an initial burst of 40. The frame and message limit is 64 KiB. The server checks active access on delivery and checks idle subscriptions every two seconds. It sends WebSocket pings every 20 seconds and allows ten seconds for the matching pong. A socket that cannot write a frame within two seconds is disconnected. Other connections keep processing independently. The server logs connection counts, timeouts, and commit timings at debug or trace levels without logging message contents or bearer credentials.

Use `relay_client_sdk::Client` in a Tokio runtime to submit commands and receive envelopes independently of any GUI. The SDK exposes a connection status watch receiver, reconnects with jitter and backoff, restores subscriptions from their last enqueued sequence, discards repeated live events, and retries in-flight commands with the same request IDs and idempotency keys. It stops retrying when credentials are rejected or the protocol is incompatible. The SDK bounds its command and event queues. Callers should consume events continuously and persist applied checkpoints if they need recovery after a client process restart. The current CLI and SDK retain pending commands only in memory.

The SDK flushes commands already queued for transmission together. The server can commit up to twelve consecutive plain messages from one socket to one channel in a single transaction. A single message is submitted immediately. Every message still counts toward the rate limit and receives its own response. See the [bounded append decision](adr/0017-bounded-text-appends.md) for lock ordering and retry handling.

The server reads a page and checks the reader's current permissions in one PostgreSQL statement. A join, departure or ten-second reconciliation also refreshes the authorized presence list. A message alone only wakes readers for a new page. The server still checks the session and role for every page, even when presence is unchanged.

The [desktop client](desktop.md) persists its own history, cursors and plain-text outbox. See the [performance measurements](runtime-performance.md) for the local cache and delivery tests.

## Unread activity

The authenticated `POST /api/v1/text/activity` endpoint accepts up to 64 distinct text channel IDs in objects with `channel_id` and an optional `read_through` sequence. It returns channel heads, read positions, unread and mention counts, and the newest unread sequence of each type. The query filters channels by current membership and role. The server clamps proposed read positions to the current channel head and advances them monotonically per account. The counts exclude the reader's own messages and are capped at 100. The desktop displays that value as 99+.

The desktop polls the activity endpoint in bounded batches while signed in. The active chat still receives messages over its existing WebSocket subscription. Mention targets resolve to eligible account IDs when a plain-text message commits. Exact usernames are case insensitive. Repeated occurrences count once per message. The initial migration indexes mentions in new messages and starts without existing read positions. Older messages can therefore appear as unread until opened or marked read. This endpoint uses JSON and leaves the existing Protobuf envelopes intact.

## Replies, editing and search

Replies and edited messages use additional fields on `TextMessage`. A reply holds the original sequence and a short excerpt from the time of sending. A new command carries the reply target so an older server rejects a reply explicitly. Channels, subscriptions and message sequences remain compatible with the earlier client.

- `PUT /api/v1/text/{channel}/messages/{sequence}` saves a plain message from its original author given the current revision and replacement text. The server rejects stale changes with `text_edit_conflict`. Edit revisions do not advance the delivery cursor or trigger new unread counts and mention notifications.
- `POST /api/v1/text/{channel}/revisions` accepts up to 160 sequence and revision pairs. It returns up to twelve newer versions of those messages. The desktop reconciles the displayed history periodically and preserves newer versions across delayed responses.
- `POST /api/v1/text/{channel}/search` accepts a text query, optional exact author username and exclusive `before` sequence. PostgreSQL indexes words and matches quoted phrases. Responses contain up to twelve newest-first results and the next cursor. `GET /api/v1/text/{channel}/context/{sequence}` loads the original message and nearby preceding history.

Deploy the server migrations before shipping the new desktop. See the [decision record](adr/0018-text-message-history.md) for the synchronization design.

## Direct threads and files

An accepted friend can open a private thread with `POST /api/v1/direct-threads/{peer}`. Both accounts get the same channel. The paginated `GET /api/v1/direct-threads` lists open direct conversations for the caller. Existing text subscription, replay, search and read markers apply to these channels.

To publish a file, send bytes to `POST /api/v1/text/{channel}/files?name=…&key=…` with `Content-Length` and the lowercase SHA-256 digest in `X-Relay-Content-Sha256`. Reuse the UUID key and the exact bytes and name after a lost acknowledgement. Fetch bytes through `GET /api/v1/text/{channel}/files/{sequence}` after authorizing the caller. The Protobuf message carries file metadata. The client checks the size and digest before preview or save.

Upload limits are 16 MiB per file, 256 MiB and 1,000 files per account. The control service bounds concurrent transfers. Set reverse proxy request limits and timeouts to accommodate uploads on this route. See [the decision record](adr/0019-direct-chat-and-files.md).

## Verify

Set the PostgreSQL environment for a disposable database and run:

```powershell
cargo test --locked -p relay-server realtime -- --ignored --nocapture
```

These tests run clients over real sockets against PostgreSQL. They exercise concurrent writes, paging, repeated requests, loss of the TCP connection, automatic replay, presence, permission changes, malformed and oversized frames, connection limits, and recovery after a non-reading client hits its write deadline. See the [text stream ADR](adr/0004-realtime-text-streams.md) for the persistence and delivery decisions.

The `text_activity_counts_background_channels_and_keeps_read_marks_monotonic` integration test covers mentions and read positions across channels, including idempotent sends and restricted channel access.

To include a 30-second TCP cut and print loopback delivery and catch-up timings from an optimized build:

```powershell
$env:RELAY_TEST_TEXT_LONG_OUTAGE = '1'
cargo test --release --locked -p relay-server realtime_group_delivery_history_and_reconnect -- --ignored --nocapture
Remove-Item Env:RELAY_TEST_TEXT_LONG_OUTAGE
```

To distinguish isolated delivery times from queueing under load, use the same disposable database and run these probes separately.

```powershell
cargo test --release --locked -p relay-server text_single_message_delivery -- --ignored --nocapture
cargo test --release --locked -p relay-server text_repeated_bursts_with_concurrent_readers -- --ignored --nocapture
```

The first waits for delivery and acknowledgment before submitting another message. The second uses two publishers and six additional reading sockets, checks all eight streams for uninterrupted sequence order and reports p50, p95, p99 and maximum delivery latency. See the [measurements](runtime-performance.md#text-delivery) for the test setup and results.
