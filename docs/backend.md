# Control backend

For passwordless onboarding, provider callbacks, and connecting external identities to existing users, see the [federated identity guide](federated-identity.md). Federated sign-in issues the same Relay session credentials used by the API examples below.

The control server manages users, sessions, communities, memberships, invitations, and text and voice channel metadata. PostgreSQL preserves this state across control server restarts. The [identity and access ADR](adr/0003-control-identity-and-access.md) explains the decisions behind the implementation.

## Run and register

Start PostgreSQL and configure `RELAY_DATABASE_URL` as shown in the [root README](../README.md). Run the control server with `cargo run --locked -p relay-server`. The public HTTP listener defaults to loopback. Set `RELAY_SERVER_BIND` to a specific IP address when a reverse proxy or platform ingress needs to reach it across a container boundary. The private media authorization listener always binds to loopback. Terminate HTTPS at the ingress for remote clients, configure proxy timeouts and limits, and keep authorization headers, request bodies, and credential responses out of proxy logs. The [Render pilot runbook](render.md) covers a container deployment for login and text chat.

In another terminal set the same database environment, then issue a server invitation. The command returns JSON with the invitation ID and its plaintext token. Pass the token privately and use the ID to revoke it.

```powershell
$invite = cargo run --quiet --locked -p relay-server -- invite | ConvertFrom-Json
$base = 'http://127.0.0.1:8080/api/v1'
$credentials = @{
    username = 'alice'
    password = (Read-Host 'Account password' -MaskInput)
    invitation = $invite.token
}
$account = Invoke-RestMethod "$base/auth/register" -Method Post -ContentType application/json -Body ($credentials | ConvertTo-Json)
Remove-Variable credentials, invite
$headers = @{ Authorization = "Bearer $($account.token)" }
$community = Invoke-RestMethod "$base/communities" -Method Post -Headers $headers -ContentType application/json -Body '{"name":"Friends"}'
Invoke-RestMethod "$base/communities/$($community.id)/channels" -Method Post -Headers $headers -ContentType application/json -Body '{"name":"Lounge","kind":"voice","minimum_role":"member"}'
```

Use `cargo run --locked -p relay-server -- invite revoke <invitation-id>` to revoke unused server invitations. These grant account registration without joining a community. Community invitations grant member access to a single community and work for both new and existing accounts. Both invitation types expire after 24 hours and can be used once. An existing member cannot consume another invitation for that community. Community managers can review status without retrieving the token.

Usernames are 3–32 ASCII letters, digits, or underscores and are stored in lowercase. Passwords require at least 15 characters and allow up to 1024 UTF-8 bytes. The server stores salted Argon2id PHC strings. The operator and clients should keep bearer credentials in a trusted secret store or the platform credential store. Session and grant expiry values are Unix seconds. Sessions last up to 30 days, with up to 20 active sessions per user. A password change requires the current password and revokes every session. Use login to obtain a fresh one.

## REST contracts

The routes below are relative to `/api/v1`. JSON bodies require `Content-Type: application/json`. All routes except register and login require `Authorization: Bearer <session-token>`. Responses containing credentials are marked `Cache-Control: no-store`, as are other API responses.

| Method and path | Body or result |
|---|---|
| `POST /auth/register` | Send `username`, `password`, `invitation`. Returns 201 with `user`, `session`, and `token`. |
| `POST /auth/login` | Send `username` and `password`. Returns the same structure with 200. |
| `PUT /auth/password` | Send `current_password` and `new_password`. Returns 204. |
| `GET /me` | Returns `id`, `username` and optional `display_name`, `picture_id` and `banner_id`. |
| `PATCH /me/identity` | Edit the current user's `username`, `display_name` (100 characters), `picture` or `banner`. A username conflict returns 409. |
| `PATCH /communities/{community}/identity` | Managers can edit `name`, `description` (160 characters), `picture` or `banner`. |
| `GET /pictures/{picture_id}` | Returns the current [thumbnail](adr/0013-identity-pictures.md) as a Base64 JSON string to authorized viewers. |
| `GET /pictures/{picture_id}/preview` | Returns a JSON pair of the Base64 poster and a boolean indicating whether a loop exists. Accepts either poster ID. |
| `GET /pictures/{picture_id}/motion` | Returns a Base64 zlib frame sequence. An absent or inaccessible loop returns 404. |
| `GET /sessions` | Returns the `current` session ID and active `sessions` with IDs and expiry times. |
| `DELETE /sessions/current`, `DELETE /sessions/{session}` | Log out or revoke another session belonging to this account. |
| `GET /communities`, `POST /communities` | Lists the caller's communities or creates a private community with `name`. The creator becomes its owner. |
| `GET /communities/{community}`, `PUT /communities/{community}` | Reads community details or replaces its `name`. |
| `GET /communities/{community}/members` | Lists members with `user_id`, `username`, `role`, optional `display_name` and `picture_id`. |
| `PUT /communities/{community}/members/{user}`, `DELETE /communities/{community}/members/{user}` | Sets `role` or removes the membership. Non-owners can leave by deleting their own membership. |
| `GET /communities/{community}/invitations`, `POST /communities/{community}/invitations` | Lists invitations or creates a member invitation without a request body. Creation returns `id`, `expires_at`, `status`, and `token`. |
| `DELETE /communities/{community}/invitations/{invitation}` | Revokes an active invitation scoped to that community. |
| `POST /invitations/redeem` | Send `token` to join a community with an existing account. Returns the community ID and role. |
| `GET /directory/users?q={username}` | Exact case-insensitive Relay username lookup. Returns the ID and username or `null`. |
| `GET /directory/communities?q={name}` | Search public community names. Returns a paginated result with membership status. |
| `PUT /communities/{community}/visibility` | Owner-only update with `is_public`. Publishing revokes active community invitations. |
| `POST /communities/{community}/join` | Join a public community as a member. Safe to retry. |
| `GET /friends` | Lists the caller's friends and pending requests with incoming and accepted flags. |
| `POST`, `PUT`, `DELETE /friends/{user}` | Request, accept an incoming request, or remove a friendship or request. |
| `GET /communities/{community}/channels`, `POST /communities/{community}/channels` | Lists visible channels or creates one with `name`, `kind` (`text` or `voice`), and `minimum_role`. |
| `GET /communities/{community}/channels/{channel}`, `PUT /communities/{community}/channels/{channel}`, `DELETE /communities/{community}/channels/{channel}` | Reads, replaces `name` and `minimum_role`, or deletes a channel. Channel kind remains fixed. |
| `POST /communities/{community}/channels/{channel}/voice-grants` | Issues a 60-second grant for an accessible voice channel when the private media listener is enabled. |

Community, channel, membership, and invitation collections return up to 50 entries in `items` and an optional `next` ID. Pass it as `?after=<UUID>` to continue. Roles are `member`, `admin`, and `owner`. An owner can change member and admin roles. Administrators and owners manage invitations, the community name, and channels within their own role. Administrators can remove members. Owners can remove members and administrators. Owners retain their role and membership.

Errors use `{"error":"code"}`. Responses use 401 for missing or invalid authentication, 403 when a visible operation requires more privilege, 404 for inaccessible or missing resources, 409 for conflicts, 429 for rate limits, and 503 when work or dependencies are unavailable. Client inputs are bounded to 8 KiB of JSON per public request except for the two identity edits, which accept 6 MiB. Allow those paths through the reverse proxy before deploying the desktop update. Identity edits preserve omitted or null fields. Send an empty string to clear a picture, banner, display name or description. A replacement picture uses standard padded Base64 of exactly 65,536 RGBA8 bytes. A banner uses 388,800 bytes (540 × 180). Include `picture_motion` or `banner_motion` only alongside its replacement poster. Omitting the motion field on replacement clears that loop. See [the frame format and limits](adr/0015-identity-banners-and-motion.md). Password work has four worker permits, at most 60 attempts per minute across the process, and at most ten attempts per minute per normalized login name, password-change account, or registration path. The API admits at most 64 concurrent public and internal handlers. The service logs route patterns, results, and timings without raw paths, credentials, or payloads.

## Slash command administration

All paths below are under `/api/v1` and require a bearer session. Owners and administrators manage commands up to their own role. The channel catalog returns only enabled commands the caller can run in that text channel.

| Method | Path | Purpose |
|---|---|---|
| GET | `/communities/{community}/commands` | List managed commands and their effective settings |
| GET | `/communities/{community}/channels/{channel}/commands` | List available command names, descriptions, and argument types |
| POST | `/communities/{community}/commands/{name}` | Create a custom command |
| PUT | `/communities/{community}/commands/{name}` | Update a custom command or override a built-in |
| DELETE | `/communities/{community}/commands/{name}` | Delete a custom command or restore built-in defaults |

A command name starts with a lowercase ASCII letter and uses up to 32 lowercase ASCII letters, digits, underscores, or hyphens. Create and update bodies contain `description`, `response`, `minimum_role`, `channel_id`, and `enabled`. Set `response` to `null` for built-ins. Omit `channel_id` or set it to `null` to permit any accessible text channel in the community. A community can have up to 32 custom commands. The [realtime protocol](realtime.md#slash-command-invocation) describes invocation and retries.

## Media authorization contract

To enable the private authorizer, set `RELAY_MEDIA_AUTH_PORT` (for example, 8082) and `RELAY_MEDIA_NODE_TOKEN` (32 random bytes encoded as unpadded base64url) in the control server environment. Both variables must be set together. To generate a development secret in PowerShell 7:

```powershell
$env:RELAY_MEDIA_AUTH_PORT = '8082'
$nodeKey = [System.Security.Cryptography.RandomNumberGenerator]::GetBytes(32)
$env:RELAY_MEDIA_NODE_TOKEN = [Convert]::ToBase64String($nodeKey).TrimEnd('=').Replace('+','-').Replace('/','_')
Remove-Variable nodeKey
```

A successful grant response contains `room_id`, `token`, and `expires_at`. The room ID is the voice channel ID. Grant lifetime is capped by the underlying session. A node checks the grant via `POST /internal/v1/voice/authorize` on the private port with the node secret as its bearer credential. The JSON body contains `room_id` and the client's grant `token`. The response returns `user_id`, `session_id`, `room_id`, and `expires_at`. Validation checks the room, grant expiry, session, membership, and channel visibility. The public API port does not serve this route. Leave the private port unproxied.

The SFU claims an unused grant with `POST /internal/v1/voice/claim` and renews it with `POST /internal/v1/voice/renew`. These routes use the same node authentication and grant body as the preflight endpoint. Claiming makes the grant single use and starts a 15-second lease. Denied or unavailable renewal closes the active media peer. When Coturn issuance is configured, the public grant also carries an optional `turn` object with `url`, `username`, `credential`, and `expires_at`. See the [voice guide](voice.md) and [real-time text guide](realtime.md) for client setup.

## Verify

Run the workspace checks in the [root README](../README.md). Against disposable PostgreSQL with `RELAY_DATABASE_URL` and any needed `PGPASSWORD` set, run:

```powershell
cargo test --locked -p relay-server -- --include-ignored
```

The database tests create persistent sample accounts and communities. Point them at an empty test database, such as a separate database created with `docker compose exec -T postgres createdb -U relay relay_backend_test`. Update the database name in `RELAY_DATABASE_URL` before running the tests. They cover migrations, readiness, single-use and concurrent registration, revoked and expired credentials, password change, membership permissions, cross-community isolation, and authorization of scoped voice grants. CI runs the same suite against its own PostgreSQL service.
