# 0011 Instance discovery and friendships

Status **Accepted**

## Context

Relay users need to find each other and discover communities on their instance after signing in. Community owners control who can discover and join their communities.

## Decision

- Require a Relay session for discovery. Look up people by exact Relay username and return their Relay ID and username. External identity associations keep the visibility rules in [ADR 0007](0007-federated-identity.md).
- Store one row per unordered friendship pair. The requester and recipient can cancel or remove the relationship. Only the recipient can accept a request. Requests and removals are safe to repeat.
- Communities start private. Owners may publish a community's ID and name in search. Any signed-in account can join a public community at member rank. Channel permissions still apply to all members.
- Publishing a community revokes unused invitations. The server serializes publication with invitation issuance and public joins. Returning to private removes the community from discovery while preserving existing members and their roles.

## Consequences

Friendships and discovery are scoped to one Relay instance. Friendship conveys no community permissions. A removed member may rejoin a public community. A separate ban policy would be needed to exclude a specific account from public admission.
