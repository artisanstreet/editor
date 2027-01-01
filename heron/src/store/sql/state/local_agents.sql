StateLocalAgentsRow | WITH waiting AS (
    SELECT items.thread_id FROM items INDEXED BY items_live_by_thread
    WHERE items.status IN ('running', 'awaiting_user') AND items.status = 'awaiting_user'
      AND (items.kind_type IS NOT 'question'
        OR EXISTS (SELECT 1 FROM runs WHERE runs.id = items.run_id AND runs.status = 'running'))
)
SELECT task.body, task.id, task.thread_id, task.position, child.body AS child,
       EXISTS(SELECT 1 FROM waiting WHERE thread_id = json_extract(child.body, '$.id')) AS is_waiting
FROM threads AS child
LEFT JOIN items AS task ON task.id = json_extract(child.body, '$.spawned_by')
WHERE json_extract(child.body, '$.parent_thread_id') = cast(?1 as text)
  AND json_extract(child.body, '$.spawned_by') IS NOT NULL
ORDER BY child.seq
