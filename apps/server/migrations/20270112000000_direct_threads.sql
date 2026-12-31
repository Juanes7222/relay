ALTER TABLE relay.communities ADD COLUMN direct boolean NOT NULL DEFAULT false;
ALTER TABLE relay.communities ADD CHECK (NOT direct OR NOT is_public);

CREATE TABLE relay.direct_threads (
    lower_user uuid NOT NULL REFERENCES relay.users ON DELETE CASCADE,
    upper_user uuid NOT NULL REFERENCES relay.users ON DELETE CASCADE,
    community_id uuid NOT NULL UNIQUE,
    channel_id uuid NOT NULL UNIQUE,
    PRIMARY KEY (lower_user, upper_user),
    FOREIGN KEY (community_id, channel_id)
        REFERENCES relay.channels (community_id, id) ON DELETE CASCADE,
    CHECK (lower_user < upper_user)
);
CREATE INDEX direct_threads_by_upper_user ON relay.direct_threads (upper_user, lower_user);

CREATE FUNCTION relay.revoke_direct_membership() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    DELETE FROM relay.memberships m
    USING relay.direct_threads t
    WHERE t.lower_user = OLD.lower_user AND t.upper_user = OLD.upper_user
      AND m.community_id = t.community_id AND m.user_id IN (OLD.lower_user, OLD.upper_user);
    RETURN OLD;
END;
$$;

CREATE TRIGGER revoke_direct_membership_after_unfriend
AFTER DELETE ON relay.friendships
FOR EACH ROW EXECUTE FUNCTION relay.revoke_direct_membership();
