PendingRow | SELECT id,thread_id FROM items WHERE status='awaiting_user' ORDER BY position LIMIT ?1
