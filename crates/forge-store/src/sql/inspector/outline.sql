SELECT id, position, outline, COALESCE(json_extract(body, '$.kind.images'), '[]')
FROM items INDEXED BY items_outline
WHERE thread_id = ?1 AND outline IS NOT NULL
ORDER BY position
