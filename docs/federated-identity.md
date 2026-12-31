# Federated identity

Relay uses its own user UUIDs and sessions. A provider verifies ownership of an external identity during sign-in, registration, linking, or profile import. Messages, community roles, channel access, and media grants still use the Relay account UUID.

## Configure providers

Set `RELAY_PUBLIC_ORIGIN` to the public control origin, such as `https://relay.example.com`. Use the same origin in the desktop and provider dashboards. HTTPS is required for remote clients. HTTP loopback is available for local development when the provider accepts the callback. The reverse proxy routes `/api/v1/` to the control server and uses path-only access logs for federation endpoints. Exclude query strings, cookies, authorization headers, and request or response bodies from logs and traces.

Set `RELAY_FEDERATION_CONFIG` to a server-local JSON file. Restart the control server after changing it. For example:

```json
[
  {
    "id": "discord",
    "kind": "discord",
    "client_id": "REPLACE_WITH_DISCORD_CLIENT_ID",
    "client_secret_env": "RELAY_DISCORD_CLIENT_SECRET"
  },
  {
    "id": "google",
    "kind": "google",
    "client_id": "REPLACE_WITH_GOOGLE_CLIENT_ID",
    "client_secret_env": "RELAY_GOOGLE_CLIENT_SECRET"
  },
  {
    "id": "steam",
    "kind": "steam"
  },
  {
    "id": "organisation",
    "kind": "oidc",
    "label": "Organisation account",
    "issuer": "https://identity.example.com/realms/relay",
    "client_id": "relay",
    "client_secret_env": "RELAY_ORGANISATION_CLIENT_SECRET",
    "token_auth": "client_secret_basic",
    "enabled": false
  }
]
```

Load secret environment variables into the control server from the deployment's secret manager or a protected service environment. The configuration names the variables. The public desktop and SFU require none of these secrets. Generic issuers and discovered endpoints are administrative trust inputs. Configure each issuer deliberately and allow outbound HTTPS to its discovery, JWKS, token and optional UserInfo endpoints.

Register `https://relay.example.com/api/v1/auth/federation/callback/<id>` exactly as the redirect URI for each OAuth or OIDC client. Steam gets the instance's origin as its OpenID realm.

| Provider | Setup and identity proof | Profile import |
| --- | --- | --- |
| Discord | Register a confidential application in the Developer Portal. Relay exchanges the code with S256 PKCE, checks the authorization response issuer, and reads the stable user ID from `/users/@me` with `identify`. | Display name, avatar URL, and profile link from the same `identify` scope when requested in Relay. |
| Google | Configure an OAuth **Web application** client and consent screen. Use the registered redirect URI. Google OIDC Discovery provides endpoints and signing keys. Relay uses the subject from the verified ID token. | Explicit `profile` scope, using verified claims or subject-bound UserInfo. |
| Steam | Enable the provider in the file. Steam OpenID 2.0 returns a SteamID. Relay sends the assertion to Steam over HTTPS for signature verification. | Verified Steam profile link. No Steam Web API key is required. |
| Generic OIDC | Configure a trusted HTTPS issuer, code flow with S256 PKCE, and RS256 or ES256 ID tokens. Use an exact discovery issuer, including any path. Relay supports public clients and confidential clients using `client_secret_basic` or `client_secret_post`. | Explicit `profile` scope. Fields depend on issuer configuration and consent. |

Use unique provider IDs and issuers. Invalid entries are skipped with a sanitized server diagnostic. When `RELAY_FEDERATION_CONFIG` is set, startup requires a readable configuration, a valid public origin and at least one enabled, valid provider. A provider's registration or sign-in may fail if discovery, credentials, or the upstream service are unavailable. Relay continues to serve existing sessions during upstream outages. For pairwise OIDC subjects, preserve the client registration and issuer when migrating a deployment.

See the provider contracts for [Discord OAuth 2.0](https://docs.discord.com/developers/topics/oauth2), [Google OpenID Connect](https://developers.google.com/identity/openid-connect/openid-connect), [Steamworks authentication](https://partner.steamgames.com/doc/features/auth), [OpenID 2.0](https://openid.net/specs/openid-authentication-2_0.html), and [OpenID Connect Discovery](https://openid.net/specs/openid-connect-discovery-1_0.html).

## Upgrade and operate

1. Back up PostgreSQL and preserve the current control server configuration. Start the updated server to apply the additive migration.
2. Existing passwords and Relay bearer sessions continue to work. Open **Sessions** to link an external identity on the existing account. Old sessions can verify with the existing password before changing sign-in methods.
3. Choose **Continue with** a provider and authorize in the system browser on the same device. Relay signs you in automatically. On an open-registration instance, Relay creates an account and assigns a username on first sign-in. For a new account on an invitation-only instance, choose **Register with invite** and enter the invitation in the desktop before continuing. Use a current desktop and server for sign-in without pairing codes.
4. Use **Connect another account** to add a provider. Authorize it in the browser on the same device. Relay completes the connection automatically and refreshes the list of connected accounts. Connecting, verifying with a provider, and importing a profile without pairing codes require a current desktop and server. Account connections and imported profile fields are private by default. Opt in to sharing external profile information with people in shared communities.

New registrations default to providers on a federated server. `RELAY_LEGACY_REGISTRATION=true` explicitly keeps password registration for older clients. An instance with no `RELAY_FEDERATION_CONFIG` defaults to password registration. Set `RELAY_LEGACY_REGISTRATION=false` to disable it explicitly. Password users retain their existing login and password-change paths. Passwordless users sign in again after expiration to receive a fresh Relay session. Use **Sessions** to revoke other sessions on the same account. Provider-side suspension affects later verifications. Account recovery after loss of every credential requires an instance-specific operator recovery policy.

Set `RELAY_OPEN_FEDERATED_REGISTRATION=true` to let people register with a verified identity from a configured provider. The default requires an invitation. Open registration requires provider configuration at startup. It applies only to provider registrations and grants no community access. The desktop needs the updated provider-directory contract to show the invitation-free form.

A disconnected identity can be linked again after new proof. Disconnecting or disabling an external sign-in method leaves existing Relay sessions independently revocable. Prefer revoking unwanted sessions directly. The server protects the last eligible configured method during concurrent changes.

## Client contract

All paths are under `/api/v1`.

| Route | Purpose |
| --- | --- |
| `GET /auth/providers` | Discover configured sign-in providers and whether password registration or open federated registration is enabled. |
| `POST /auth/federation` | Start a `continue` by provider ID with `loopback_port`, a random UUID `loopback_key`, and an optional invitation. The desktop listens on `127.0.0.1` and opens the returned browser URL. The legacy `login` and `register` operations still use manual pairing. |
| `POST /me/federation/browser` | Start a bearer-authenticated browser operation with `loopback_port`, `loopback_key`, and a `request` object containing the operation. `link` accepts a provider ID and `sign_in_enabled`, which defaults to true. `verify` accepts a provider ID. `profile` accepts a connected account UUID. |
| `POST /me/federation` | Start the same account operations with manual pairing for older clients. |
| `POST /auth/federation/{id}/complete` | Submit the desktop proof in JSON. Automatic attempts also submit the `receipt` from the browser request to `/relay/federation/{loopback_key}/{receipt}` on loopback. Management attempts require the original Relay session. Results are `pending`, `signed_in` with a Relay login, or `updated`. |
| `POST /auth/federation/{id}/cancel` | Cancel an uncompleted transaction using the desktop proof and applicable Relay bearer. |
| `GET /me/external-accounts` | Inspect linked accounts, verification status, and profile preferences. |
| `PUT /me/external-accounts/{id}` and `DELETE /me/external-accounts/{id}` | Update visibility, sign-in eligibility, or imported data, or disconnect the account. |
| `PUT /me/external-accounts/{id}/profile` and `DELETE /me/profile` | Explicitly copy imported fields into the Relay profile, or clear the Relay display fields. |
| `GET /users/{id}/profile` | Read your own profile or the profile of someone in a shared community. Only visible external connections are returned. |
| `POST /auth/password/verify` | Verify an existing password for sensitive operations without creating a new session. |

Provider tokens are used only during verification and discarded. Import writes a provider profile snapshot. Copying a display name or avatar into Relay requires a separate action. Clearing the external snapshot and clearing a copied Relay profile are separate controls. The desktop exposes imported URLs and profile settings and continues to draw local avatars, which avoids contacting third-party image hosts during routine use. Long-lived provider grants, game presence, libraries, social integrations, and passkeys remain future work.

## Validate a deployment

Run the workspace checks and the PostgreSQL suite described in the README. The federation suite simulates provider responses while exercising the actual Relay HTTP handlers, protocol checks, and database mutations. Verify real providers separately using administrator-owned test applications and accounts. Confirm all callbacks return to the same instance, sign in through each linked identity, and verify that REST access, WebSocket admission, and media revocation follow the Relay session.
