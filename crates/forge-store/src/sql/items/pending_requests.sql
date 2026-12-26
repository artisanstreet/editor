SELECT i.id, json_extract(t.body, '$.title'),
       coalesce(i.kind_type, json_extract(i.body, '$.kind.type')) = 'question'
FROM items i INDEXED BY items_awaiting_position
LEFT JOIN threads t ON t.id = i.thread_id
WHERE i.status = 'awaiting_user'
ORDER BY i.position
LIMIT ?1
