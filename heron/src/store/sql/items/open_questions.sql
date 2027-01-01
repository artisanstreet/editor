ItemRow | SELECT body, id, thread_id, position
FROM items INDEXED BY items_live_by_thread
WHERE thread_id = ?1
  AND status IN ('running', 'awaiting_user') AND status = 'awaiting_user'
  AND kind_type = 'question'
ORDER BY position
