SELECT body, id, thread_id, position FROM items WHERE run_id=?1 AND status='cancelled' ORDER BY position
