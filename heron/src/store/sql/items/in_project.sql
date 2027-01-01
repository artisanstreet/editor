ItemsInProjectRow | SELECT i.body, i.id, i.thread_id, i.position, t.body AS thread
FROM items i LEFT JOIN threads t ON t.id = i.thread_id
WHERE i.id = ?1
