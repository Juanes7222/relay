# 0010 Operational isolation

Status **Accepted**

## Context

A startup error in federation configuration could silently change the registration policy. The SFU used one membership notification for every room. Realtime commands could present a transient database failure as a rejected draft. These behaviors tie otherwise independent users and workflows to configuration or activity outside their scope.

## Decision

- When federation is configured, require at least one valid enabled provider and a valid public origin at startup. Skip invalid individual entries if another provider remains. Upstream provider availability is checked when the provider is used. Existing Relay sessions continue to depend on the control plane.
- Treat a realtime command's database availability failure as a connection-level interruption. Reconnect and replay unacknowledged commands through the existing SDK. Message writes retain their original idempotency keys. The desktop reserves its failed-outbox state for a rejected operation.
- Scope SFU membership and publication notifications to the affected room. Stop new admission during service shutdown and release the signaling, forwarding, and peer resources before process exit, subject to a deadline.
- Keep deployment to one control server, one SFU, one PostgreSQL database, and the administrator's reverse proxy. Use standard PostgreSQL logical backups and validate them against a separate restored database before relying on them.

## Consequences

A configuration error now fails startup with a sanitized diagnostic when no usable federation provider remains. To run without federation, unset its configuration and explicitly choose the registration policy. Recovery uses the existing wire format, channel authorization and session revocation behavior. The SFU readiness endpoint describes the process admission lifecycle. Control readiness and a real authorized call check its external dependencies.
