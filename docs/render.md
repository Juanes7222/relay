# Relay pilot on Render

The [Dockerfile](../Dockerfile) builds the Linux control server from `Cargo.lock` and runs it as an unprivileged user. [The Blueprint](../render.yaml) defines a single Free web service in Ohio. Free services can sleep when idle. After a cold start, wait for the readiness endpoint before signing in. [Render Free plan limits](https://render.com/docs/free).

Run the backend on Render and use the existing Supabase project as its managed PostgreSQL database. Both desktop clients connect to the HTTPS origin on Render. Relay handles authentication, invitations, and WebSockets. The backend connects to PostgreSQL through SQLx using `RELAY_DATABASE_URL`.

## Review the target database

1. Confirm the Supabase project is dedicated to the pilot. When approved, turn off its **Data API** in the dashboard. This keeps the SQLx migration history in `public` off the generated API even on projects with automatic default grants. Keep the `relay` schema private. For a project that already serves API clients, review existing consumers and database privileges before changing its settings. [Supabase Data API security](https://supabase.com/docs/guides/api/securing-your-api).
2. In the Supabase SQL Editor, run the read-only check for an existing Relay schema and SQLx migration history.

   ```sql
   SELECT to_regnamespace('relay') AS relay_schema,
          to_regclass('public._sqlx_migrations') AS sqlx_history;
   ```

   A fresh target returns `NULL` for both. If either exists, identify its owner and review the recorded migrations before proceeding. If another database already holds pilot accounts or messages, back it up and restore it to a verified target before switching the backend. Starting against a fresh target creates an empty Relay instance.
3. Approve the first deployment with the real database URL. Startup, including the `invite` command, applies the [embedded SQLx migrations](../apps/server/migrations). On a fresh target they create the `relay` schema, its application tables and indexes, and the history table `public._sqlx_migrations`. Expect the initial schema to include identity, community, message, and media authorization tables.

## Configure and deploy on Render

1. In Supabase, open **Connect → Session pooler** and copy the PostgreSQL URI on port `5432`. Replace the password placeholder locally, percent-encoding the password if it contains URI-reserved characters. Keep the pooler hostname and the project suffix in the username. Session pooling supports Relay's prepared statements and session settings, including the five-second statement timeout. Download the PostgreSQL CA certificate from **Database → Settings**. [Supabase connection modes](https://supabase.com/docs/guides/database/connecting-to-postgres) · [TLS setup for the session pooler](https://supabase.com/docs/guides/database/psql).
2. In [Render](https://dashboard.render.com/), use the branch with `render.yaml` to create or update the `relay-pilot` Blueprint. If the initial form requires `RELAY_DATABASE_URL` before you can add the CA, use `postgresql://127.0.0.1:1/relay` temporarily. The service will stay unready until you supply the real URL. To deploy directly from the public Git repository, create a **Web Service** using the pilot branch, region **Ohio**, runtime **Docker**, and plan **Free**. Use `/health/ready` as the health check, set `RELAY_LEGACY_REGISTRATION=true`, and set Auto-Deploy to **Off**. Confirm that the form shows the free instance before submitting. [Render Blueprints](https://render.com/docs/infrastructure-as-code) · [Render Web Services](https://render.com/docs/web-services).
3. In **Secret Files**, add a file named `supabase-ca.crt` and paste the downloaded PEM certificate. On the new service form, find **Secret Files** under **Advanced**. On an existing service, open **Environment**. Render mounts the file under `/etc/secrets/`. For a service configured manually, set `PGSSLROOTCERT=/etc/secrets/supabase-ca.crt`, which the Blueprint already sets. Relay enforces `verify-full` for non-loopback PostgreSQL, using that CA and the hostname in the URI. [Render secret files](https://render.com/docs/configure-environment-variables#secret-files).
4. If the Supabase project has database network restrictions, allow the web service's CIDR ranges from **Connect → Outbound** in Render. Supabase applies database network restrictions to its pooler, too. Leave media authorization and TURN unset for this pilot. [Render outbound IPs](https://render.com/docs/outbound-ip-addresses) · [Supabase network restrictions](https://supabase.com/docs/guides/platform/network-restrictions).
5. Once the migration has been approved, enter the complete URI as `RELAY_DATABASE_URL` in Render. On the new service form, select **Deploy web service**. For an existing service, save the staged environment and deploy the intended revision using **Manual Deploy**. Keep the URI and database password in Render's environment settings.
6. Request `https://YOUR-SERVICE.onrender.com/health/ready`. Expect HTTP 204 once PostgreSQL is reachable and the migrations have finished. Render terminates HTTPS and forwards WebSocket upgrades for chat. [WebSockets on Render](https://render.com/docs/websocket).

## Configure Google and Discord sign-in

1. Register the public Render origin with the operator's Google and Discord OAuth applications. Use `https://YOUR-SERVICE.onrender.com/api/v1/auth/federation/callback/google` and `https://YOUR-SERVICE.onrender.com/api/v1/auth/federation/callback/discord`, respectively. Configure Google for external users when the pilot is open to the public. A Google app in testing can only be used by its configured test users. [Google OAuth](https://developers.google.com/identity/protocols/oauth2/web-server) · [Discord OAuth](https://docs.discord.com/developers/topics/oauth2).
2. In Render, add a secret file named `relay-federation.json` using the Google and Discord entries from the [federated identity guide](federated-identity.md). Replace the client ID placeholders with the IDs from the provider dashboards. Put `RELAY_GOOGLE_CLIENT_SECRET` and `RELAY_DISCORD_CLIENT_SECRET` in the Render service environment.
3. Set `RELAY_FEDERATION_CONFIG=/etc/secrets/relay-federation.json`, `RELAY_PUBLIC_ORIGIN` to the public HTTPS origin, `RELAY_OPEN_FEDERATED_REGISTRATION=true` and `RELAY_LEGACY_REGISTRATION=false`. Deploy after all the settings are in place. Password sign-in remains available for existing password accounts.
4. Check `/api/v1/auth/providers` on the public service for the configured providers and `open_federated_registration: true`. Install the updated desktop client and choose **Continue with Google** or **Continue with Discord**. Authorize in the browser on the same device. Relay creates the account and signs in automatically on first use. For a private community, issue an invitation from **Community settings → Members**. The second person can redeem it from **Community settings → Overview**.

## Test discovery with two accounts

1. Deploy the discovery revision after approving its database migration and taking a backup. Startup applies the migration automatically. It keeps existing communities private.
2. After installing a desktop build from that revision, open **Discover** and enter the other person's exact Relay username. Send a friend request, then have the other person open **Discover** and refresh the friends list to accept.
3. To test public joining, create a community and have its owner enable **Public community** in **Community settings → Overview**. Have the other person find it in **Discover**, select **Join** and open the community. To test the private path, create a separate community and follow the invitation flow.

## Invite two users on a password-only instance

1. Once readiness returns HTTP 204, issue the first site invitation from the repository root in PowerShell 7. Use the same revision as the deployed service and the Supabase CA file you downloaded. Enter the complete session pooler URI when prompted. The URI is masked in the terminal and the temporary environment variables are cleared when the command exits. If Supabase restricts database access by IP, allow your computer's public IPv4 address while issuing the invitation and remove that entry afterward.

   ```powershell
   $previousCa = $env:PGSSLROOTCERT
   $previousUrl = $env:RELAY_DATABASE_URL
   try {
       $env:PGSSLROOTCERT = (Resolve-Path -LiteralPath (Read-Host 'Supabase CA file')).Path
       $env:RELAY_DATABASE_URL = Read-Host 'Supabase session pooler URI' -MaskInput
       cargo run --locked -p relay-server -- invite
   } finally {
       $env:RELAY_DATABASE_URL = $previousUrl
       $env:PGSSLROOTCERT = $previousCa
   }
   ```

   On a paid service with Dashboard Shell, `/usr/local/bin/relay-server invite` uses the deployed environment. Keep the output private. Invitations expire after 24 hours and can be redeemed once.

2. On each Windows PC, configure the public HTTPS origin as the desktop server address. The existing installer accepts `/SERVERURL=https://YOUR-SERVICE.onrender.com`. An installation in manual mode shows the **Server address** field. To override an installed address, set `RELAY_DESKTOP_SERVER_URL` and restart Relay. A custom HTTPS domain can retain the same desktop configuration when the hosting endpoint changes. See the [Windows distribution guide](desktop-release.md) and [desktop guide](desktop.md).
3. Register the first account with the site invitation. Create a private community and a text channel visible to members. Issue a community invitation and share it privately with the second user. They can use it during account creation to join the community, or redeem it from an existing account.
4. Have both users sign out and back in with their own passwords. Open the same text channel, exchange messages in both directions, then restart one client and confirm that it can load the history. Redeploy the service once and confirm that the clients reconnect and their existing accounts and messages are still available.

If startup cannot connect to PostgreSQL, verify the session pooler URI, the CA file path and contents, the Supabase project's availability, and any network restrictions. If migrations fail, check the database role's privileges and SQLx history before retrying. If chat does not reconnect, verify that both clients use the Render HTTPS origin and are members of the same channel. Keep passwords, database URLs, session tokens, and invite tokens out of logs and support reports.

## Enable voice, camera, and screen sharing

The pilot starts with login and text chat. Its HTTPS health check verifies the control server and database. The default desktop voice address uses the same hostname, so a chat-only deployment leaves `/voice/{room}` absent.

The Docker image includes the SFU. Set `RELAY_EMBEDDED_MEDIA=true` to serve its authenticated WebSocket on the same HTTPS ingress. Render forwards one HTTP port. Place a public Coturn server on a host that can accept TURN and relay traffic, as described in the [voice guide](voice.md). [Render port binding](https://render.com/docs/web-services#port-binding)

Configure these together in Render before enabling embedded media.

| Variable | Value |
| --- | --- |
| `RELAY_EMBEDDED_MEDIA` | `true` |
| `RELAY_MEDIA_AUTH_PORT` | `8082`, bound to loopback |
| `RELAY_MEDIA_NODE_TOKEN` | A new 32-byte random token encoded as unpadded base64url |
| `RELAY_MEDIA_IP` | `0.0.0.0` |
| `RELAY_ICE_RELAY_ONLY` | `1` |
| `RELAY_TURN_URL` | The public Coturn URI used by both the SFU and desktop clients |
| `RELAY_TURN_SHARED_SECRET` | The matching Coturn REST credential secret, stored as a Render secret |

Enable `use-auth-secret` on Coturn. Relay issues short-lived credentials separately to each desktop client and each new SFU peer. The existing client uses the same public origin for signaling.

After redeploying, verify `/health/ready` returns HTTP 204. A WebSocket upgrade to `/voice/{room}` for a valid room UUID without a grant should return HTTP 401. A 404 indicates the media route is missing. Join the same room from two different networks, speak in both directions, and check camera and screen sharing in the receiving client. The HTTP checks alone do not verify ICE or media delivery.

## Updates and data retention

The Blueprint disables deploys on code commits. Blueprint configuration sync can still trigger a deploy. Before deploying a revision with migrations, take a database backup you can restore. Use [Supabase backups](https://supabase.com/docs/guides/platform/backups) if available for your plan, or use the logical backup procedure in the [self-hosting runbook](operations.md).

Render's rollback switches the application revision. An older Relay binary refuses to start if the database records a migration newer than the ones it ships. To recover after a migration, use a fixed build that includes the applied migrations, or restore the pre-upgrade backup to a separate database and point the previous revision at that database. Keep the newer database until any writes made after the backup have been accounted for.
