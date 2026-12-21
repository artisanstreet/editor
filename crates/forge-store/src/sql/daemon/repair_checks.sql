SELECT body FROM items
WHERE thread_id = ?1 AND kind_type = 'tool' AND json_extract(body, '$.kind.tool.kind') = 'shell'
ORDER BY seq DESC
LIMIT 64
