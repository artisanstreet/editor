StateWatchedAgentRow | WITH waiting AS (
    SELECT items.thread_id FROM items INDEXED BY items_live_by_thread
    WHERE items.status IN ('running', 'awaiting_user') AND items.status = 'awaiting_user'
      AND (items.kind_type IS NOT 'question'
        OR EXISTS (SELECT 1 FROM runs WHERE runs.id = items.run_id AND runs.status = 'running'))
)
SELECT task.body, task.id, task.thread_id, task.position, child.body AS child,
       EXISTS(SELECT 1 FROM waiting WHERE thread_id = ?2) AS is_waiting
FROM (SELECT 1)
LEFT JOIN items AS task ON task.id = ?1
LEFT JOIN threads AS child ON child.id = ?2
