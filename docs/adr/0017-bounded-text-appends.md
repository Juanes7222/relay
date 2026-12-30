# 0017 Bounded text appends

Status **Accepted**

## Context

The [realtime stream](0004-realtime-text-streams.md) serializes writers on the channel row. Holding that lock across network round trips increases the wait for competing writers and readers. A burst of plain messages also used to require a separate transaction and wakeup per message.

## Decision

Drain up to twelve immediately available, valid, consecutive plain messages from the same socket and channel. There is no timer. Stop at any other frame and process it in order. Charge each message against the existing socket budget.

The server calls the security-invoker PostgreSQL function `relay.append_text` once per group. It locks the channel, membership and session, then reads the current sequence head. A volatile function under READ COMMITTED can see the preceding writer's commit in the query following the lock wait. A single statement that takes the lock and computes the head from the same snapshot can miss that commit. See [PostgreSQL function volatility](https://www.postgresql.org/docs/17/xfunc-volatility.html).

Batches containing multiple keys from one author also take a lock on the author row to avoid opposite key acquisition orders across channels. Only successful inserts consume sequence numbers. Each identical retry gets the existing receipt. Conflicting requests get their own errors. Slash commands retain the existing rendering transaction and the same channel lock.

## Consequences

One commit allows a single wakeup. Recipients continue reading authorized, ordered pages from PostgreSQL. A database failure can affect several pending requests together. The SDK retries with the original keys. The wire format and the schema of existing messages are unchanged. The new function is installed by server migrations at startup.
