# 0003 Control identity and access

Status **Accepted**

## Context

The control plane needs to authorize private communities, channels, and future real-time operations. Relay initially runs one control server and one SFU. The desktop and SFU need a stable contract without depending on PostgreSQL schema details.

## Decision

- Use the Axum control server with versioned REST/JSON for identity and administration. The existing Protobuf envelope remains the contract for binary signaling and future interactive traffic.
- Use RustCrypto Argon2id with randomized salts and PHC strings for passwords. Run password hashing outside the async executor with bounded concurrency and request frequency. Issue opaque 256-bit bearer credentials from the system random source. Store a SHA-256 digest of each session, invitation, and media grant. Sessions expire after 30 days and can be revoked immediately. Changing a password revokes every session and serializes with session creation.
- Make all registration invitation only. An operator issues account invitations from the server command line. Community managers can issue expiring, single-use member invitations for registration or admission of existing accounts. Redeeming an invitation and applying the associated changes are one PostgreSQL transaction.
- Use three community roles and one minimum role per channel. Use UUIDs and foreign keys for resource identity and containment. Create the owning membership in the same transaction as the community. The API disallows removing the owner or assigning the owner role. Serialize changes within a community on its PostgreSQL row before rechecking the acting member's role.
- Issue a short-lived voice grant bound to an authenticated session and a single voice channel. A media node can validate the grant through a separately bound loopback HTTP listener with its own bearer secret. Authorization checks current permissions. Foreign keys remove grants on channel deletion, membership removal, or session revocation. Raising a channel's minimum role or demoting a member removes newly inaccessible grants.
- Terminate HTTPS at a reverse proxy and keep application listeners on loopback. The media authorization listener is for the co-located node and must stay out of public proxy routes.

## Alternatives considered

Self-contained signed session tokens would still need a revocation lookup and key management for immediate permission changes. Opaque credentials reuse the PostgreSQL source of truth. A per-user or per-channel ACL would express finer rules, but the initial three-role hierarchy covers the private community workflows. Media validation through a private HTTP contract keeps the SFU independent of the database. Distributed session or authorization caches can be evaluated when multiple nodes actually need them.

## Consequences

The server depends on PostgreSQL for all protected operations. Explicit role and channel checks must also be reused by future messaging and presence handlers. The API supports device sessions and operator-managed onboarding. Account recovery, ownership transfer, bans, and fine-grained ACLs need later designs. Voice grants define room admission. The current SFU still accepts the Phase 0 development token. Production voice requires the SFU to call the private authorizer, consume grants, and disconnect active peers when control-plane access is revoked.
