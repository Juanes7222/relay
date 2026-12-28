CREATE TABLE relay.users (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    username text NOT NULL UNIQUE CHECK (username ~ '^[a-z0-9_]{3,32}$'),
    password_hash text NOT NULL
);

CREATE TABLE relay.sessions (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES relay.users ON DELETE CASCADE,
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL CHECK (expires_at > created_at),
    UNIQUE (id, user_id)
);
CREATE INDEX sessions_by_user ON relay.sessions (user_id, id);
CREATE INDEX sessions_by_expiry ON relay.sessions (expires_at);

CREATE TABLE relay.communities (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80)
);

CREATE TABLE relay.memberships (
    community_id uuid NOT NULL REFERENCES relay.communities ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES relay.users ON DELETE CASCADE,
    role smallint NOT NULL CHECK (role IN (0, 1, 2)),
    PRIMARY KEY (community_id, user_id)
);
CREATE UNIQUE INDEX one_owner_per_community ON relay.memberships (community_id) WHERE role = 2;
CREATE INDEX communities_by_member ON relay.memberships (user_id, community_id);

CREATE TABLE relay.channels (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    community_id uuid NOT NULL REFERENCES relay.communities ON DELETE CASCADE,
    name text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    kind smallint NOT NULL CHECK (kind IN (0, 1)),
    minimum_role smallint NOT NULL CHECK (minimum_role IN (0, 1, 2)),
    UNIQUE (community_id, name),
    UNIQUE (community_id, id)
);
CREATE INDEX channels_by_community ON relay.channels (community_id, id);

CREATE TABLE relay.invitations (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    community_id uuid REFERENCES relay.communities ON DELETE CASCADE,
    created_by uuid REFERENCES relay.users ON DELETE SET NULL,
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL CHECK (expires_at > created_at),
    redeemed_by uuid REFERENCES relay.users ON DELETE SET NULL,
    redeemed_at timestamptz,
    revoked_at timestamptz,
    CHECK (redeemed_at IS NULL OR revoked_at IS NULL)
);
CREATE INDEX invitations_by_community ON relay.invitations (community_id, id);

CREATE TABLE relay.voice_grants (
    token_hash bytea PRIMARY KEY CHECK (octet_length(token_hash) = 32),
    session_id uuid NOT NULL,
    user_id uuid NOT NULL,
    community_id uuid NOT NULL,
    channel_id uuid NOT NULL,
    expires_at timestamptz NOT NULL,
    FOREIGN KEY (community_id, channel_id) REFERENCES relay.channels (community_id, id) ON DELETE CASCADE,
    FOREIGN KEY (session_id, user_id) REFERENCES relay.sessions (id, user_id) ON DELETE CASCADE,
    FOREIGN KEY (community_id, user_id) REFERENCES relay.memberships (community_id, user_id) ON DELETE CASCADE
);
CREATE INDEX voice_grants_by_session ON relay.voice_grants (session_id);
CREATE INDEX voice_grants_by_channel ON relay.voice_grants (community_id, channel_id);
CREATE INDEX voice_grants_by_member ON relay.voice_grants (community_id, user_id);
CREATE INDEX voice_grants_by_expiry ON relay.voice_grants (expires_at);
