# 0001 Development foundation

Status **Accepted**

## Context

The project starts on Windows and requires a modular control server, a native desktop client, a separate media boundary, and shared binary contracts. See sections 5, 6, 8, and 11 of the [project specification](../../Proyecto_Relay.md).

## Decision

- Use a Cargo workspace with three entry points and a shared Protobuf crate. Keep HTTP probes and PostgreSQL startup in the control server, local preferences in the desktop, and WebRTC in the media executable.
- Use SQLx with application-owned, embedded migrations. The first PostgreSQL migration establishes the `relay` namespace. SQLite uses a single connection with WAL and an initial appearance preference to exercise persistence on the real desktop entry point.
- Generate v1 types with Prost and a vendored `protoc`. Use Buf's `FILE` compatibility checks against the Git base revision to protect schema consumers alongside the encoded wire fixtures.
- Use the stable WebRTC.rs 0.21 line for the loopback startup check. Keep its types inside the media transport module. Use Iced's software renderer for the initial settings window.
- Run a single Compose PostgreSQL instance for development. The container binds to loopback and reads its development password from a local file. Runtime configuration comes from the environment. CI builds on Windows and Linux and uses the same Compose service for the PostgreSQL test.

## Alternatives considered

An initial library for each subsystem would introduce boundaries ahead of their first consumers. Keep modules with the entry point that owns them and extract a library when actual consumers emerge. A system-wide `protoc` and standalone migration CLI would add machine prerequisites. Vendored code generation and embedded migrations give Cargo ownership of those steps.

## Consequences

The workspace builds without a running database or a global Protobuf compiler. SQLx verifies the initial queries and migrations through runtime tests. Add offline query metadata if a later increment adopts compile-time query checking. The desktop preference is machine-local. Account-scoped caching and credential storage need their own migrations and boundaries when those features are introduced.

The media check verifies initialization and SDP codec advertisement. Group forwarding, capture, encoding, signaling, and transport security acceptance require the multimedia integration phase. The first control server binds to loopback for development health probes. Authentication, production HTTPS/WSS, and deployment configuration arrive with the first feature increments.
