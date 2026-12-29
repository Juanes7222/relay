CREATE TABLE relay.slash_commands (
    community_id uuid NOT NULL REFERENCES relay.communities ON DELETE CASCADE,
    name text NOT NULL CHECK (name ~ '^[a-z][a-z0-9_-]{0,31}$'),
    description text NOT NULL CHECK (octet_length(description) BETWEEN 1 AND 160),
    response text CHECK (octet_length(response) BETWEEN 1 AND 2048),
    minimum_role smallint NOT NULL CHECK (minimum_role BETWEEN 0 AND 2),
    channel_id uuid,
    enabled boolean NOT NULL,
    PRIMARY KEY (community_id, name)
);

-- A deleted channel's scope must stay restricted until a manager changes it.
COMMENT ON COLUMN relay.slash_commands.channel_id IS
    'A text channel in this community at configuration time. A deleted channel ID matches no channel.';

ALTER TABLE relay.text_messages ADD COLUMN slash_invocation jsonb;
