ItemRow | SELECT items.body, items.id, items.thread_id, items.position
FROM items INDEXED BY items_live_by_thread
WHERE items.thread_id = ?1
  AND items.status IN ('running', 'awaiting_user') AND items.status = 'awaiting_user'
  AND (items.kind_type IS NOT 'question'
    OR EXISTS (SELECT 1 FROM runs WHERE runs.id = items.run_id AND runs.status = 'running'))
ORDER BY items.position
