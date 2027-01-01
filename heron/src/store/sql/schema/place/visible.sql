Command | INSERT INTO entries(key, position, version)
SELECT ?2|position, position, 0 FROM items INDEXED BY items_transcript_rows
WHERE thread_id=?1 AND parent_id IS NULL AND work=0 ORDER BY position
