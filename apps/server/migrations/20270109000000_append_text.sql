-- Run the whole append in the caller's transaction. Each query in this
-- VOLATILE function sees a fresh snapshot at READ COMMITTED after lock waits.
CREATE FUNCTION relay.append_text(
    p_channel uuid, p_session uuid, p_author uuid, p_keys uuid[], p_bodies text[]
) RETURNS TABLE (
    message_id uuid, message_sequence bigint, created_at_ms bigint,
    author_username text, inserted boolean
) LANGUAGE plpgsql VOLATILE SECURITY INVOKER SET search_path = pg_catalog AS $$
DECLARE
    head bigint;
    i integer;
BEGIN
    IF p_keys IS NULL OR cardinality(p_keys) NOT BETWEEN 1 AND 12
       OR cardinality(p_keys) IS DISTINCT FROM cardinality(p_bodies) THEN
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
        INSERT INTO relay.text_messages AS t (channel_id, sequence, author_id, client_message_id, body)
        VALUES (p_channel, head + 1, p_author, p_keys[i], p_bodies[i])
        ON CONFLICT (author_id, client_message_id) DO NOTHING
        RETURNING t.id, t.sequence, floor(extract(epoch FROM t.created_at) * 1000)::bigint
            INTO message_id, message_sequence, created_at_ms;
        inserted := FOUND;
        IF inserted THEN
            head := head + 1;
        ELSE
            -- A null ID represents a conflicting key. Never return another channel's receipt.
            SELECT t.id, t.sequence, floor(extract(epoch FROM t.created_at) * 1000)::bigint
                INTO message_id, message_sequence, created_at_ms
                FROM relay.text_messages t
                WHERE t.author_id = p_author AND t.client_message_id = p_keys[i]
                  AND t.channel_id = p_channel AND t.slash_invocation IS NULL AND t.body = p_bodies[i];
        END IF;
        RETURN NEXT;
    END LOOP;
END;
$$;
