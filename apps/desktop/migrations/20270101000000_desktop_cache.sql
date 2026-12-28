CREATE TABLE desktop_state (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    preferences TEXT NOT NULL DEFAULT '{}',
    profile TEXT
) STRICT;

INSERT INTO desktop_state(id) VALUES(1);

CREATE TABLE channel_catalog (
    origin TEXT NOT NULL,
    account TEXT NOT NULL,
    data TEXT NOT NULL,
    PRIMARY KEY (origin, account)
) STRICT;

CREATE TABLE cached_text (
    origin TEXT NOT NULL,
    account TEXT NOT NULL,
    channel TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    data TEXT NOT NULL,
    PRIMARY KEY (origin, account, channel, sequence)
) STRICT;

CREATE TABLE text_cursor (
    origin TEXT NOT NULL,
    account TEXT NOT NULL,
    channel TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    PRIMARY KEY (origin, account, channel)
) STRICT;

CREATE TABLE outgoing_text (
    origin TEXT NOT NULL,
    account TEXT NOT NULL,
    channel TEXT NOT NULL,
    key TEXT NOT NULL,
    body TEXT NOT NULL,
    failed INTEGER NOT NULL DEFAULT 0 CHECK(failed IN(0,1)),
    PRIMARY KEY (origin, account, key)
) STRICT;
