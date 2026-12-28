CREATE TABLE relay.text_messages (
    channel_id uuid NOT NULL REFERENCES relay.channels ON DELETE CASCADE,
    sequence bigint NOT NULL CHECK (sequence > 0),
    id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    author_id uuid NOT NULL REFERENCES relay.users,
    client_message_id uuid NOT NULL,
    body text NOT NULL CHECK (octet_length(body) BETWEEN 1 AND 4096),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (channel_id, sequence),
    UNIQUE (author_id, client_message_id)
);
