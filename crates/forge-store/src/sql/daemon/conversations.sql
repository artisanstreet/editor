SELECT p.id, t.id IS NULL,
    CASE WHEN t.id IS NULL THEN json_extract(p.body, '$.name') END, (
    SELECT json_extract(i.body, '$.updated_at')
    FROM items i
    WHERE i.thread_id = t.id
      AND i.kind_type IN ('user_message', 'assistant_message')
    ORDER BY i.position DESC
    LIMIT 1
)
FROM projects p LEFT JOIN threads t ON t.id = 'daemon-' || p.id
WHERE coalesce(json_extract(p.body, '$.removed'), 0) = 0
ORDER BY p.rowid
