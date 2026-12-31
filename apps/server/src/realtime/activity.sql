WITH visible AS (
    SELECT c.id, c.community_id, request.mark,
        coalesce((SELECT max(sequence) FROM relay.text_messages WHERE channel_id = c.id), 0) AS head,
        coalesce(saved.sequence, 0) AS previous
    FROM unnest($3::uuid[], $4::bigint[]) AS request(channel_id, mark)
    JOIN relay.channels c ON c.id = request.channel_id AND c.kind = $5
    JOIN relay.memberships m ON m.community_id = c.community_id AND m.user_id = $2 AND m.role >= c.minimum_role
    JOIN relay.sessions s ON s.id = $1 AND s.user_id = m.user_id AND s.expires_at > now()
    LEFT JOIN relay.text_read saved ON saved.user_id = m.user_id AND saved.channel_id = c.id
), written AS (
    INSERT INTO relay.text_read (user_id, community_id, channel_id, sequence)
    SELECT $2, community_id, id, least(mark, head)
    FROM visible
    WHERE least(mark, head) > previous
    ORDER BY id
    ON CONFLICT (user_id, channel_id) DO UPDATE
    SET sequence = greatest(relay.text_read.sequence, excluded.sequence)
    RETURNING channel_id, sequence
)
SELECT v.id AS channel_id, v.head, state.read_through,
    unread.count AS unread, unread.latest AS latest_unread,
    mentions.count AS mentions, mentions.latest AS latest_mention
FROM visible v
LEFT JOIN written w ON w.channel_id = v.id
CROSS JOIN LATERAL (SELECT greatest(v.previous, coalesce(w.sequence, 0)) AS read_through) state
CROSS JOIN LATERAL (
    SELECT count(*) AS count, coalesce(max(sequence), 0) AS latest
    FROM (
        SELECT sequence FROM relay.text_messages
        WHERE channel_id = v.id AND sequence > state.read_through AND author_id <> $2
        ORDER BY sequence DESC LIMIT $6
    ) recent
) unread
CROSS JOIN LATERAL (
    SELECT count(*) AS count, coalesce(max(sequence), 0) AS latest
    FROM (
        SELECT sequence FROM relay.text_mentions
        WHERE channel_id = v.id AND user_id = $2 AND sequence > state.read_through
        ORDER BY sequence DESC LIMIT $6
    ) recent
) mentions;
