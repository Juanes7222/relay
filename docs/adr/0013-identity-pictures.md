# 0013 Profile and community identity edits

Status **Accepted**

## Context

Names and small pictures appear in multiple desktop views. Existing list endpoints are paginated, and the control client caps each response at 256 KiB. Provider profile links are optional and can identify a viewer to third parties if fetched directly.

## Decision

Use authenticated JSON PATCH requests for atomic edits. Retain UUID ownership, username normalization and uniqueness, community manager checks and the existing owner-only visibility action. A profile edit targets only the caller. Display names and uploaded portraits share the existing shared-community visibility boundary. Exact username searches still return only usernames and IDs. A public community lists its description and icon with its name.

The desktop decodes a bounded local file and sends a square thumbnail of 128 × 128 tightly packed RGBA8 pixels in row order, encoded as standard padded Base64. The control server validates the byte count and stores one current thumbnail per resource in PostgreSQL. It does not decode user-supplied image formats or fetch remote assets. A fresh random picture ID on replacement allows memory caching without embedding pixels in catalog, member list or real-time traffic. A read rechecks visibility even if the caller knows the picture ID. Replacement and removal invalidate the old ID.

## Consequences

Each image uses 64 KiB before database compression and roughly 86 KiB in JSON. The two edit routes allow 96 KiB. No object store or separate thumbnail service is required. Original files cannot be recovered or recropped from the thumbnail. A client must reselect a file for a different crop.

Back up PostgreSQL and apply the additive migration with the updated server before deploying the desktop. Existing clients can continue using the community rename route. Older catalogs and responses omit optional fields and render fallback images. The desktop surfaces an unsupported edit on older servers. Follow the database recovery procedure for rollback.
