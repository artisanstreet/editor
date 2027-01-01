Command | INSERT INTO entries(key, position, parent_id, version)
SELECT ?2|position, position, parent_id, 0 FROM items INDEXED BY items_thread_parent_position
WHERE thread_id=?1 AND parent_id IS NOT NULL ORDER BY position
