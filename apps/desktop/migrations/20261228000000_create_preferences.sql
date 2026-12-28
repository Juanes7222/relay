CREATE TABLE preferences (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    dark_mode INTEGER NOT NULL CHECK (dark_mode IN (0, 1))
) STRICT;

INSERT INTO preferences (id, dark_mode) VALUES (1, 0);
