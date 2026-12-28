# Agent Instructions

## Project context

- Read [Proyecto_Relay.md](Proyecto_Relay.md) before making architectural or feature decisions. It defines the product, technical constraints, priorities, and acceptance criteria. Consult the relevant sections and existing ADRs rather than duplicating them here.
- Respect mandatory decisions. Exercise judgment over implementation details, module organization, auxiliary dependencies, and recommended approaches. Ask for clarification only when a consequential ambiguity cannot be resolved safely.
- Inspect the existing code and repository instructions before making changes. Do not assume planned functionality already exists.

## Language and code quality

- Write code, identifiers, comments, docstrings, documentation, commit messages, and technical artifacts in English. Preserve existing product documentation unless a translation is requested.
- Follow Clean Code principles: use descriptive names, clear responsibilities, cohesive modules, and explicit boundaries. Prefer self-explanatory code over comments; explain only non-obvious intent, constraints, or invariants.
- Prefer simple, idiomatic Rust. Leverage its type system, ownership, and error handling rather than unnecessary abstractions. Avoid speculative generalization, redundant wrappers, duplicated logic, and unnecessary dependencies.
- Handle failures explicitly. Avoid panics and unchecked assumptions in recoverable runtime paths. Encapsulate unsafe code and document its safety invariants.

## Implementation

- Deliver focused, complete changes. Reuse existing components and established libraries before introducing new ones. Do not make unrelated refactors or overwrite existing user changes.
- Preserve public contracts, data compatibility, and security boundaries. Document significant architectural changes in an ADR; obtain approval before overriding mandatory project decisions.
- Keep performance requirements in mind, especially real-time paths. Avoid blocking, unnecessary allocation, or unbounded queues where latency matters. Optimize based on established techniques and relevant measurements.
- Keep secrets out of source control and logs. Validate untrusted input and enforce authorization at the appropriate boundary.

## Validation and delivery

- Add or update tests for meaningful behavior, failure cases, and regressions. Prefer behavior-based tests over implementation-coupled tests.
- Use the repository's established commands. For Rust changes, run formatting, Clippy, and relevant tests where feasible. Do not suppress legitimate warnings or weaken tests to make checks pass.
- Update affected documentation and configuration when behavior or contracts change. Do not duplicate the project specification.
- Report what changed, what was verified, and any remaining limitations or risks. Be explicit about checks that could not run. Never claim unverified functionality or performance results.

## Development commands

- Run `cargo build --workspace --locked` and `cargo test --workspace --locked` from the workspace root.
- Check formatting with `cargo fmt --all -- --check` and lint with `cargo clippy --workspace --all-targets --locked -- -D warnings`.
- Run `buf format --diff --exit-code` and `buf lint` for protocol changes, and `cargo deny --locked check` for dependency policy.
- Follow [README.md](README.md) for PostgreSQL setup and the opt-in migration test.
