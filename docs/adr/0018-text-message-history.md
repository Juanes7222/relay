# 0018 Text replies, revisions and search

Status **Accepted**

## Decision

Keep each stored message and its original delivery sequence. Replies reference a message in the same channel and carry a short quote captured at commit. Edits require the original author and a matching revision. The server keeps the first body for create retry validation and keeps the edited content in the same row. Commands retain their server-rendered results.

Extend Protobuf additively for reply commands and message metadata. The old append function remains available for rollback. An old server cannot mistake the dedicated reply payload for a plain send.

The desktop fetches newer revisions by sequence for the bounded set of messages it displays. History and search read the latest committed rows from PostgreSQL. This keeps new-message ordering, unread counters and mention delivery tied to creation. Search uses a PostgreSQL full-text index and keyset pagination after applying the usual access check.

## Alternatives and consequences

A separate durable edit event stream would provide immediate edits and replay across every channel. It would add another cursor and retained events for changes already represented by current message rows. Bounded refresh keeps the existing delivery protocol and cache behavior. Visible edits can take several seconds to arrive. Search covers the whole authorized channel while connected and the cached subset while offline. The full-text index is built on existing message history when the migration runs.
