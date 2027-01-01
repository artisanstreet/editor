ItemRow | SELECT body, id, thread_id, position FROM items
WHERE id IN (SELECT value FROM json_each(?1))
