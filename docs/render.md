# Render pilot for login and text chat

The [Dockerfile](../Dockerfile) builds the Linux control server from `Cargo.lock` and runs it as an unprivileged user. [The Blueprint](../render.yaml) defines a single Starter web service in Ohio. Starter is a paid plan with Dashboard Shell access for issuing invitations. The pilot covers username and password accounts, private communities, and real-time text chat.

## Deploy

1. In [Render](https://dashboard.render.com/), create a managed **Postgres** instance in Ohio with PostgreSQL 17. Choose a plan based on how long you need the trial data. Free databases expire. Remove any allow-from-anywhere rule under the database's access controls. Copy the **External Database URL** from its Connect menu and treat it as a secret. [Render Postgres setup](https://render.com/docs/postgresql-creating-connecting) · [Free instance limits](https://render.com/docs/free).
2. Create a **Blueprint** from the Git branch containing `render.yaml`. Review the Starter plan before applying it. Paste the external database URL into the `RELAY_DATABASE_URL` secret field. Keep the hostname that Render supplies, since Relay verifies the PostgreSQL certificate against it. [Blueprint setup](https://render.com/docs/infrastructure-as-code).
3. Open the new web service's **Connect → Outbound** tab. Add all listed CIDR ranges to the database's external access controls. These ranges can be shared with other services in the region, so the database also relies on its credentials and TLS. If the first deploy attempted to start before the rules were in place, run **Manual Deploy → Deploy latest commit** after saving them. [Outbound IP ranges](https://render.com/docs/outbound-ip-addresses).
4. Open the web service's `https://…onrender.com/health/ready`. Expect HTTP 204 once the database is reachable and migrations have run. The control server listens on `0.0.0.0` inside the container and uses Render's `PORT`. Render terminates HTTPS and carries the WebSocket upgrade used by chat. Leave media authorization, TURN, and federation configuration unset for this pilot. [Render WebSockets](https://render.com/docs/websocket).

Render's internal database connection string uses a different hostname and relies on the provider's private network. This pilot uses the TLS-verified external endpoint with restricted ingress to preserve Relay's non-loopback database transport policy. Keep the URL in the Render service environment.

## Invite two users and verify the trial

1. In the Render web service's **Shell**, issue a site invitation for the first account. Keep the output private. Invitations expire after 24 hours and can be redeemed once.

   ```sh
   /usr/local/bin/relay-server invite
   ```

2. On each Windows PC, configure the public HTTPS origin as the desktop server address. The existing installer accepts `/SERVERURL=https://YOUR-SERVICE.onrender.com`. An installation in manual mode shows the **Server address** field. To override an installed address, set `RELAY_DESKTOP_SERVER_URL` and restart Relay. A custom HTTPS domain can retain the same desktop configuration when the hosting endpoint changes. See the [Windows distribution guide](desktop-release.md) and [desktop guide](desktop.md).
3. Register the first account with the site invitation. Create a private community and a text channel visible to members. Issue a community invitation and share it privately with the second user. They can use it during account creation to join the community, or redeem it from an existing account.
4. Have both users sign out and back in with their own passwords. Open the same text channel, exchange messages in both directions, then restart one client and confirm that it can load the history. Redeploy the service once and confirm that the clients reconnect and their existing accounts and messages are still available.

If readiness fails, inspect the service's startup logs and verify the database URL, outbound CIDR rules, and database availability. If chat does not reconnect, check the Render service events and verify that both clients use the HTTPS origin and are members of the same channel. Keep passwords, database URLs, session tokens, and invite tokens out of logs and support reports.

## Updates and data retention

The Blueprint uses manual service deployments. Before applying changes that include migrations, take a database backup you can restore. Use Render's paid recovery features or the logical backup procedure in the [self-hosting runbook](operations.md). A service rollback switches the application revision. Restoring database state requires a separate recovery action. Review the database plan and export any trial data you need before it expires or you delete the resources.
