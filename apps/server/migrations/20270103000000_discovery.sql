ALTER TABLE relay.communities ADD COLUMN is_public boolean NOT NULL DEFAULT false;

CREATE INDEX public_communities_by_id ON relay.communities (id) WHERE is_public;

CREATE TABLE relay.friendships (
    lower_user uuid NOT NULL REFERENCES relay.users ON DELETE CASCADE,
    upper_user uuid NOT NULL REFERENCES relay.users ON DELETE CASCADE,
    requester uuid NOT NULL,
    accepted boolean NOT NULL DEFAULT false,
    PRIMARY KEY (lower_user, upper_user),
    CHECK (lower_user < upper_user),
    CHECK (requester IN (lower_user, upper_user))
);

CREATE INDEX friendships_by_upper_user ON relay.friendships (upper_user, lower_user);
