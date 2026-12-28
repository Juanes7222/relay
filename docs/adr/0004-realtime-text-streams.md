# 0004 Realtime text streams

Status **Accepted**

## Context

Text commands need durable acceptance, stable ordering, and recovery after disconnects. Presence is temporary. Relay starts with a single control server and already has PostgreSQL, session credentials, channel roles, and versioned Protobuf envelopes.

## Decision

- Mount an authenticated binary WebSocket on the public control listener. Reuse existing bearer sessions, channel identifiers, and the membership role hierarchy. Negotiate the major version with the existing hello exchange. Add only new Protobuf fields.
- Store each accepted message as a durable row and its channel's creation event. Serialize writers on the channel row to assign sequence numbers in commit order. Protect retries with a unique constraint on author and client-generated message ID. Reuse of a key with different content or a different channel is rejected.
- Wake subscribed connections in memory after commit. Subscriptions always read ordered rows from PostgreSQL using their last transmitted sequence. A periodic read reconciles interrupted notifications. The message row already provides a durable replay log, so a separate outbox table or dispatcher would duplicate persistent state at this stage.
- Track presence by authorized channel subscription. Coalesce updates into snapshots and collapse multiple connections from one user into a single entry. A disconnected socket releases its subscriptions, and current session and channel permissions govern new deliveries.
- Bound transport frames, commands, sessions, subscriptions, replay batches, and write time. Disconnect slow consumers so they can resume from their cursors. Keep the shared client worker independent of rendering. It restores subscriptions and retries in-flight commands with their original identifiers.

## Alternatives considered

A global sequence alone does not ensure that an earlier sequence commits before a later one. Per-channel ordering avoids both that race and a global write lock. A live-only broadcast stream would require coordinating a separate historical snapshot with delivery. Reading the same durable stream for live delivery and replay closes that gap. Distributed pub/sub and an outbox become relevant when events need independent external consumers or multiple service instances.

## Consequences

Chat requires PostgreSQL for authorization and delivery. The control service retains messages as long as their channel exists. History is paged by sequence and available only to current authorized channel members. Presence is instance-local and scoped to subscribed channels. The SDK keeps its pending commands and cursors in memory. Durable offline storage, text edits and deletions, and community-wide availability are separate increments.
