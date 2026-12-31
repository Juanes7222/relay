CREATE TABLE relay.text_read (
    user_id uuid NOT NULL,
    community_id uuid NOT NULL,
    channel_id uuid NOT NULL,
    sequence bigint NOT NULL CHECK (sequence > 0),
    PRIMARY KEY (user_id, channel_id),
    FOREIGN KEY (community_id, channel_id) REFERENCES relay.channels (community_id, id) ON DELETE CASCADE,
    FOREIGN KEY (community_id, user_id) REFERENCES relay.memberships (community_id, user_id) ON DELETE CASCADE
);
CREATE INDEX text_read_by_channel ON relay.text_read (community_id, channel_id);
CREATE INDEX text_read_by_membership ON relay.text_read (community_id, user_id);

CREATE TABLE relay.text_mentions (
    channel_id uuid NOT NULL,
    sequence bigint NOT NULL,
    user_id uuid NOT NULL REFERENCES relay.users ON DELETE CASCADE,
    PRIMARY KEY (channel_id, user_id, sequence),
    FOREIGN KEY (channel_id, sequence) REFERENCES relay.text_messages ON DELETE CASCADE
);
CREATE INDEX text_mentions_by_message ON relay.text_mentions (channel_id, sequence);
CREATE INDEX text_mentions_by_user ON relay.text_mentions (user_id);

CREATE FUNCTION relay.record_text_mentions() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog
AS $$
BEGIN
    INSERT INTO relay.text_mentions (channel_id, sequence, user_id)
    SELECT DISTINCT NEW.channel_id, NEW.sequence, u.id
    FROM regexp_matches(
        NEW.body COLLATE "C", '(?<![A-Za-z0-9_@])@([A-Za-z0-9_]{3,32})(?![A-Za-z0-9_])', 'g'
    ) AS matches(name)
    JOIN relay.users u ON u.username = lower(matches.name[1] COLLATE "C")
    JOIN relay.channels c ON c.id = NEW.channel_id
    JOIN relay.memberships m ON m.community_id = c.community_id
        AND m.user_id = u.id AND m.role >= c.minimum_role
    WHERE u.id <> NEW.author_id
    ON CONFLICT DO NOTHING;
    RETURN NEW;
END;
$$;

CREATE TRIGGER text_mentions_after_insert
AFTER INSERT ON relay.text_messages
FOR EACH ROW WHEN (NEW.slash_invocation IS NULL AND strpos(NEW.body, '@') > 0)
EXECUTE FUNCTION relay.record_text_mentions();
