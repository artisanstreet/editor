Command | INSERT INTO entries(key, position, run_id, kind, version)
SELECT ?2|position, position, run_id, kind_type, 0 FROM items INDEXED BY items_work_spans
WHERE thread_id=?1 AND parent_id IS NULL AND work=1 ORDER BY position
