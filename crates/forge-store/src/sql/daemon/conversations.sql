SELECT p.id, (
    SELECT json_extract(i.body, '$.updated_at')
    FROM items i
    WHERE i.thread_id = t.id
      AND i.kind_type IN ('user_message', 'assistant_message')
    ORDER BY i.position DESC
    LIMIT 1
)
FROM projects p JOIN threads t ON t.id = 'daemon-' || p.id
WHERE coalesce(json_extract(p.body, '$.removed'), 0) = 0
