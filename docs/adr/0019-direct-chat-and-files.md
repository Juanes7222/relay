# 0019 Direct chat and file transfer

Status **Accepted**

## Decision

Represent each accepted friend pair's private thread using the text channel storage and delivery pipeline. The two users are ordinary members of an internal community. The API excludes internal communities from community lists and management, and the database prevents publication. Opening from either friend locks the same pair and returns the same thread. Removing the friendship deletes both memberships in the same transaction. This revokes history, subscriptions and file downloads. A renewed friendship can reopen the same history.

Upload one file per message through the authorized HTTP route. Commit the bytes, metadata and text sequence together. Keep bytes in a separate PostgreSQL table and return only metadata on chat and history paths. The sender supplies byte length and SHA-256. The receiver verifies size and digest before previewing or saving. The desktop renders a bounded image preview on demand and saves other files explicitly. The upload itself needs an online session.

## Consequences

The control service can ship the new Protobuf attachment field additively. Older clients receive the file name in the existing body field. Deploy the migration and server ahead of the desktop. PostgreSQL backups include attachment bytes. The separate file quota and transfer concurrency limit bound storage and memory for small private instances. A future object-storage implementation can preserve the transfer contract.
