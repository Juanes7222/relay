# 0014 Community slash commands

Status **Accepted**

## Context

Community members need discoverable commands from the chat composer. Managers need to configure which commands are available and define reusable responses. Relay has an existing community role hierarchy, text channels with server-side access checks, and a durable realtime text stream.

## Decision

- Scope definitions to a community and a lowercase name. Built-ins have server-defined defaults and per-community overrides. A community can add up to 32 custom commands using plain-text templates with `{user}` and `{text}` substitutions.
- Use authenticated REST for management and discovery. Managers can require an existing community role and optionally restrict a command to one text channel. Configuration writes serialize with other community administration. A deleted channel leaves its command scope unavailable until a manager changes it.
- Add `InvokeSlashCommand` to the binary v1 WebSocket envelope. The server checks current session, text-channel access, and effective command configuration. The durable text transaction publishes the result under the caller's identity and records the original invocation alongside it. Retries use the existing message idempotency key and return the committed result, including for nondeterministic commands.
- Use existing `TextAccepted`, `TextCreated`, and history payloads for results. Older clients can read results as ordinary messages. The desktop discovers availability from the server before invoking and submits commands while online. The SDK retains in-flight requests through transport reconnection.

## Alternatives considered

Parsing `/` inside `CreateText` would change the behavior of existing SDKs and older chat messages. A separate result stream would require additional ordering, storage, delivery, and cache behavior. External applications and programmable handlers require installation, isolation, and authorization contracts beyond the native command and template scope.

## Consequences

Command results are visible to members who can read the destination channel. A command's role restriction governs invocation. Configuration and command evaluation are independently concurrent, with an invocation observing the committed definition read during its transaction. Replay uses the original result after rechecking access to the channel. Deploy the server migration and command routes before enabling the feature in desktop clients.
