SELECT i.body, i.id, i.thread_id, i.position, t.body
FROM threads t
LEFT JOIN items i ON i.id = ?2
WHERE t.id = ?1
