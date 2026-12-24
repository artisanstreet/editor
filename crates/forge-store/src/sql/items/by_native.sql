SELECT body, id, thread_id, position FROM items INDEXED BY items_native WHERE thread_id=?1 AND native_id=?2 AND native_id IS NOT NULL AND (?3 IS NULL OR run_id=?3) ORDER BY position DESC LIMIT 1
