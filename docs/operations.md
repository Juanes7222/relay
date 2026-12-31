# Self-hosting and recovery

Relay runs one control server, one SFU and one PostgreSQL database per instance. The reference service layout puts the two Relay processes and the HTTPS reverse proxy on the same Linux host. Remote desktops use the same HTTPS origin for REST, realtime WebSockets and media signaling. WebRTC uses a separate DTLS-SRTP path. PostgreSQL and the media authorization listener stay private.

## Install and start services

1. Build from a reviewed Git revision with `cargo build --release --locked -p relay-server -p relay-media-server` on the deployment platform. Install both executables in `/opt/relay/bin` with root ownership. Keep the previous binaries, Git revision and local configuration for recovery.
2. Provision PostgreSQL 17 and a dedicated Relay role and database. The role must own the application schema and be able to apply the embedded migrations. The [Compose service](../compose.yaml) provides a single-machine database with a persistent volume. Use a protected password file and bind the database port to loopback. For a separate database host, configure full certificate verification and install the issuing CA where SQLx can read it.
3. Create the service environment files below as root with mode `0600`. Quote values according to systemd's `EnvironmentFile` syntax. Store the same independently generated node token in the shared file. The provider JSON contains environment variable names and must be readable by the control service when federation is enabled.
4. Install the [control unit](../ops/relay-server.service) and [SFU unit](../ops/relay-media-server.service) under `/etc/systemd/system`. Run `systemctl daemon-reload` and then `systemctl enable --now relay-server relay-media-server`.
5. Install the [NGINX example](../ops/relay-nginx.conf) in the `http` context, configure the actual hostname and trusted certificate paths and run `nginx -t` before reloading. Expose HTTPS and the required WebRTC or TURN ports. Do not proxy the node authorization port. The example omits HTTP entirely. Handle any certificate issuance challenge separately and serve the full certificate chain.

In `/etc/relay/control.env`:

```ini
RELAY_DATABASE_URL=postgres://relay@127.0.0.1:55432/relay?sslmode=disable
PGPASSWORD=REPLACE_WITH_DATABASE_PASSWORD
RELAY_SERVER_PORT=8080
RELAY_MEDIA_AUTH_PORT=8082
RELAY_LEGACY_REGISTRATION=false
RELAY_PUBLIC_ORIGIN=https://relay.example.com
RELAY_FEDERATION_CONFIG=/etc/relay/providers.json
RUST_LOG=info
```

For a password-only deployment, omit `RELAY_FEDERATION_CONFIG` and explicitly set `RELAY_LEGACY_REGISTRATION=true` if the instance should accept new password registrations. For federation, configure the [providers and exact callback URLs](federated-identity.md). Add the required provider secret variables to the protected service environment. Set `RELAY_TURN_URL` and `RELAY_TURN_SHARED_SECRET` together when issuing temporary desktop TURN credentials.

In `/etc/relay/media-node.env`:

```ini
RELAY_MEDIA_NODE_TOKEN=REPLACE_WITH_BASE64URL_NODE_TOKEN
```

Generate this token from 32 random bytes in unpadded base64url as shown in the [backend guide](backend.md#media-authorization-contract). Rotate it on both services in the same maintenance window.

In `/etc/relay/media.env`:

```ini
RELAY_MEDIA_AUTH_ORIGIN=http://127.0.0.1:8082
RELAY_MEDIA_PORT=8081
RELAY_MEDIA_IP=127.0.0.1
RUST_LOG=info
```

The loopback media address is suitable for local tests. For remote use, set the actual local interface that can reach peers or Coturn. Direct ICE binds OS-assigned UDP ports on that interface. Where firewall rules require a fixed public port range, use a Coturn deployment with a configured relay port range. Set `RELAY_ICE_URL`, `RELAY_ICE_USERNAME`, `RELAY_ICE_CREDENTIAL` and `RELAY_ICE_RELAY_ONLY=1` on the SFU when it must use TURN. The SFU uses its own TURN credentials and the client receives temporary credentials from the control server. Verify connection routing from outside the host network and from a restricted client network. See the [voice guide](voice.md#network-configuration).

## Verify and monitor

- Control liveness and PostgreSQL readiness are available on loopback at `http://127.0.0.1:8080/health/live` and `/health/ready`. A ready response is HTTP 204. PostgreSQL failure causes readiness to return 503 while the control process stays alive.
- The SFU serves the same probe paths on port 8081. Its readiness describes the SFU admission lifecycle. Check control readiness and an authorized media session to verify dependencies and connectivity.
- Check `journalctl -u relay-server -u relay-media-server` for startup, route status and SFU counters. Logs omit message bodies and provider tokens. The reverse proxy example disables request logs and suppresses upstream errors that could include callback parameters. Keep any additional load balancer, WAF, and access logs free of query strings, headers, cookies and bodies.
- Use the desktop call diagnostics to inspect ICE route and RTT, RTP jitter and loss, and playout and device state. RTT alone cannot diagnose the latency of a microphone-to-speaker path. Review dropped packet counters and remaining voice capacity before raising video load.
- For file sharing, apply the route-specific limits from the NGINX example. The upload route accepts up to 16 MiB and streams request bytes to Relay. Keep the lower general API limit for JSON requests. Backups include the PostgreSQL attachment table.
- Create an invitation using the protected database environment and the `relay-server invite` command. From an external desktop, verify registration, held-session behavior during a provider outage, chat replay after reconnect, and voice and screen sharing. Revoke a test session during a call and confirm its access ends.

## Back up and exercise recovery

Keep database archives in protected, encrypted storage on a separate failure domain. Archives contain private messages and credential records. Keep provider registrations, configuration, TLS material and deployment secrets backed up separately under restricted access. Use a recovery point and retention schedule that match the instance's loss tolerance.

The helper uses standard PostgreSQL custom-format dumps. Run it with PowerShell 7 and access to the Compose PostgreSQL container. Choose an archive directory that already exists and has restrictive host permissions.

```powershell
$container = docker compose ps -q postgres
./ops/postgres-recovery.ps1 -Action Backup -Container $container -Database relay -Archive /protected/relay.pgcustom
./ops/postgres-recovery.ps1 -Action Restore -Container $container -Database relay_recovery -Archive /protected/relay.pgcustom
```

Use an absolute host archive path. The PostgreSQL role defaults to `relay` and can be set with `-User`. The container must allow local authentication for that role and permit it to create the destination database. The script refuses an existing archive or destination database. Restore loads the dump in one transaction and leaves a newly created isolated database for inspection if loading fails. Investigate the error before repeating with a fresh destination. For managed PostgreSQL without Docker, use a version-compatible `pg_dump --format=custom` and `pg_restore --single-transaction --exit-on-error` against a new database with the deployment's TLS and credentials.

1. Rehearse restoration on an isolated host or isolated database. Run the target release with the recovered database and confirm that migrations and the readiness probe succeed.
2. Compare important data with the backup point. For a small quiescent drill, run [the recovery comparison query](../ops/verify-recovery.sql) against the source and restored databases with `psql -XAt -f ops/verify-recovery.sql`. Compare the table counts and digests. Also check that an existing Relay UUID still owns its external account and can load its community permissions and message history.
3. Before restoring an older snapshot to live use, consider changes after the snapshot. Revoked sessions or invitations may have been active in that snapshot, and its linked providers and roles may differ from the most recent state. Review and reconcile account links and administrative roles. If their history is uncertain, keep the recovered instance isolated until reviewed. With the service stopped, revoke recovered sessions, voice grants, and unredeemed invitations and discard outstanding federation attempts before reconnecting clients. Preserve Steam nonce records for recent assertions.

```sql
BEGIN;
DELETE FROM relay.voice_grants;
DELETE FROM relay.federation_attempts;
DELETE FROM relay.sessions;
UPDATE relay.invitations SET revoked_at = clock_timestamp()
WHERE redeemed_at IS NULL AND revoked_at IS NULL AND expires_at > clock_timestamp();
COMMIT;
```

Tell users to sign in again after recovery. Keep the replaced database until the recovery is accepted. A successful archive creation is only one part of the restore drill.

## Upgrade

Before a maintenance window, test the target release against a fresh restore of the current database. Back up the database before deploying. Stop the SFU to drain calls, stop the control server, replace the versioned binaries, then start and check control readiness before admitting users. Start the SFU and validate an authorized call with the new release. Applied SQLx migrations are immutable. If an upgrade fails, inspect the database migration history and logs. Revert binaries only when they support the migrated schema, or recover to a validated backup in a separate database and account for any writes after that backup.

Uninstalling the Windows client preserves its local data directory and Credential Manager entries. Sign out in Relay before handing over the device. Follow the [desktop data guidance](desktop.md) when moving or deleting local data.
