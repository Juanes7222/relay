-- SQLite stores rowid after the indexed columns, so account eviction can scan
-- newest first without sorting the entire history across channels.
CREATE INDEX cached_text_by_account ON cached_text(origin, account);
