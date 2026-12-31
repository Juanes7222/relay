ALTER TABLE relay.text_messages ADD COLUMN attachment jsonb;

DROP TRIGGER text_mentions_after_insert ON relay.text_messages;
CREATE TRIGGER text_mentions_after_insert
AFTER INSERT ON relay.text_messages
FOR EACH ROW WHEN (NEW.slash_invocation IS NULL AND NEW.attachment IS NULL AND strpos(NEW.body, '@') > 0)
EXECUTE FUNCTION relay.record_text_mentions();

CREATE TABLE relay.text_files (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    channel_id uuid NOT NULL,
    sequence bigint,
    owner_id uuid NOT NULL REFERENCES relay.users ON DELETE CASCADE,
    size_bytes integer NOT NULL CHECK (size_bytes BETWEEN 1 AND 16777216),
    data bytea NOT NULL CHECK (octet_length(data) = size_bytes),
    UNIQUE (channel_id, sequence),
    FOREIGN KEY (channel_id, sequence) REFERENCES relay.text_messages ON DELETE CASCADE
);
CREATE INDEX text_files_by_owner ON relay.text_files (owner_id);

CREATE TABLE relay.file_uploaders (
    user_id uuid PRIMARY KEY REFERENCES relay.users ON DELETE CASCADE
);

CREATE OR REPLACE FUNCTION relay.append_text_replies(
    p_channel uuid, p_session uuid, p_author uuid, p_keys uuid[], p_bodies text[], p_replies bigint[]
) RETURNS TABLE (
    message_id uuid, message_sequence bigint, created_at_ms bigint,
    author_username text, inserted boolean,
    body text, revision bigint, reply_to bigint, reply_author text, reply_excerpt text, error_code text
) LANGUAGE plpgsql VOLATILE SECURITY INVOKER SET search_path = pg_catalog AS $$
DECLARE
    head bigint;
    i integer;
BEGIN
    IF p_keys IS NULL OR cardinality(p_keys) NOT BETWEEN 1 AND 12
       OR cardinality(p_keys) IS DISTINCT FROM cardinality(p_bodies)
       OR cardinality(p_keys) IS DISTINCT FROM cardinality(p_replies) THEN
        RAISE EXCEPTION 'invalid text batch';
    END IF;

    -- Two batches from one author can claim retry keys in opposite orders
    -- across channels. Lock the author before the session, as in profile updates.
    IF cardinality(p_keys) > 1 THEN
        SELECT username INTO author_username FROM relay.users WHERE id = p_author FOR NO KEY UPDATE;
    ELSE
        SELECT username INTO author_username FROM relay.users WHERE id = p_author;
    END IF;

    -- Keep the same serialization point as slash commands, including retries.
    PERFORM 1 FROM relay.channels c
        JOIN relay.memberships m ON m.community_id = c.community_id
        JOIN relay.sessions s ON s.user_id = m.user_id
        WHERE c.id = p_channel AND c.kind = 0 AND m.role >= c.minimum_role
          AND s.id = p_session AND s.user_id = p_author AND s.expires_at > clock_timestamp()
        FOR NO KEY UPDATE OF c FOR SHARE OF m, s;
    IF NOT FOUND THEN
        RETURN;
    END IF;

    IF NOT EXISTS (SELECT 1 FROM relay.sessions WHERE id = p_session AND expires_at > clock_timestamp()) THEN
        RETURN;
    END IF;
    SELECT coalesce(max(sequence), 0) INTO head FROM relay.text_messages WHERE channel_id = p_channel;

    FOR i IN 1..cardinality(p_keys) LOOP
        error_code := NULL;
        reply_to := p_replies[i];
        reply_author := NULL;
        reply_excerpt := NULL;
        IF reply_to IS NOT NULL THEN
            SELECT u.username, left(parent.body, 160)
                INTO reply_author, reply_excerpt
                FROM relay.text_messages parent JOIN relay.users u ON u.id = parent.author_id
                WHERE parent.channel_id = p_channel AND parent.sequence = p_replies[i];
            IF NOT FOUND THEN
                inserted := false;
                error_code := 'invalid_reply';
                RETURN NEXT;
                CONTINUE;
            END IF;
        END IF;
        INSERT INTO relay.text_messages AS t (
            channel_id, sequence, author_id, client_message_id, body, reply_to, reply_author, reply_excerpt
        )
        VALUES (p_channel, head + 1, p_author, p_keys[i], p_bodies[i], p_replies[i], reply_author, reply_excerpt)
        ON CONFLICT (author_id, client_message_id) DO NOTHING
        RETURNING t.id, t.sequence, floor(extract(epoch FROM t.created_at) * 1000)::bigint, t.revision
            INTO message_id, message_sequence, created_at_ms, revision;
        inserted := FOUND;
        IF inserted THEN
            head := head + 1;
            body := NULL;
        ELSE
            -- A null ID represents a conflicting key. Never return another channel's receipt.
            SELECT t.id, t.sequence, floor(extract(epoch FROM t.created_at) * 1000)::bigint,
                   t.body, t.revision, t.reply_author, t.reply_excerpt
                INTO message_id, message_sequence, created_at_ms, body, revision, reply_author, reply_excerpt
                FROM relay.text_messages t
                WHERE t.author_id = p_author AND t.client_message_id = p_keys[i]
                  AND t.channel_id = p_channel AND t.slash_invocation IS NULL AND t.attachment IS NULL
                  AND coalesce(t.initial_body, t.body) = p_bodies[i]
                  AND t.reply_to IS NOT DISTINCT FROM p_replies[i];
            IF NOT FOUND THEN
                error_code := 'idempotency_conflict';
            END IF;
        END IF;
        RETURN NEXT;
    END LOOP;
END;
$$;

-- Run the whole append in the caller's transaction. Each query in this
-- VOLATILE function sees a fresh snapshot at READ COMMITTED after lock waits.
