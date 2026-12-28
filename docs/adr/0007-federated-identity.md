# 0007 Federated identity and external accounts

Status **Accepted**

## Context

Relay needs passwordless access and explicit connections to third-party accounts. Relay already owns the user IDs, invitations and sessions that authorize REST, real-time messaging and the media plane. Discord uses OAuth 2.0 for the identity endpoint, Google and generic issuers use OpenID Connect, and Steam web sign-in uses OpenID 2.0.

## Decision

- Preserve the Relay UUID and store external associations separately. The authority and verified subject form the unique external identity. PostgreSQL enforces that one external identity has one owner. Invitation redemption, registration, identity association and Relay session creation are atomic. Matching email, display name or handle does not affect ownership.
- An operator may enable open registration through the instance's configured identity providers. A verified identity can create an independent Relay account with no community membership. Private community invitations continue to authorize membership. An invitation supplied during registration is validated and redeemed within the same transaction. The server checks the registration policy both when starting an attempt and when completing it.
- Reuse Relay's opaque 30-day bearer sessions. Permit legacy credentials to coexist with provider connections. A passwordless account has a null password hash. Linking requires a recent proof of the existing Relay account and a fresh proof of the external identity. Disabling and unlinking sign-in methods require recent verification. The account row serializes eligibility and session issuance, and any alternative must have a configured provider or a legacy password.
- Use the system browser. For sign-in and registration, the desktop opens a server-generated URL with a single-use launch secret in the fragment. The Relay page clears the fragment and submits the secret to the same origin before redirecting to the provider. The server binds the provider callback to both state and a short-lived browser cookie. After verification, the browser delivers a one-time receipt to the desktop through a listener bound to an ephemeral port on IPv4 loopback. The desktop validates the listener host and per-attempt path, then sends the receipt and its independent proof over the control origin. The browser callback cannot issue a desktop session on its own. The legacy sign-in and registration API and authenticated account management use the existing pairing form. Authenticated operations also check the initiating session at completion.
- For automatic sign-in, resolve the verified provider identity before applying registration policy. An existing identity signs in to its Relay account when that method is enabled. For a new identity, the server assigns a unique Relay username if open registration or a valid invitation permits registration.
- Use S256 PKCE for OAuth and OIDC. Relay validates discovery metadata against the configured issuer. The OAuth client library handles code exchange, and the JWT library uses AWS-LC for ID token signature verification. Relay also checks issuer, audience, expiry, nonce, and any access token hash. Steam assertions must match the configured callback, contain the required signed fields, pass timestamp and replay checks, and be confirmed by Steam over HTTPS. The server uses only configured providers, rejects HTTP or redirects in provider back-channel requests, and bounds attempt lifetimes and response sizes.
- Keep account ownership, sign-in eligibility, profile consent, visibility and Relay profile fields independent. Provider credentials stay server-side and exchanged tokens are discarded. Profile import requests only the provider permissions needed for the snapshot. Future providers or capabilities can extend these boundaries when they have concrete requirements for consent, token retention or other data.

## Alternatives considered

An embedded browser would place the provider interaction inside the desktop credential boundary. An app-specific URI callback would require platform registration. A browser launch alone would allow authorization from a different device to be redeemed by the initiating client. A provider ID as a primary key would put provider availability and subject lifecycle in the business domain. Matching email to migrate old accounts would permit account association without proof of the existing account.

## Consequences

Administrators configure providers per deployment and keep a consistent HTTPS callback origin. Existing sessions survive provider outages. Disabling an external credential affects future sign-ins through that credential. Session revocation retains the existing REST, real-time and media rules. A configured alternate provider can be unavailable during an outage, so users benefit from independent alternatives. Use the [operator guide](../federated-identity.md) for setup, migration and deployment validation.
