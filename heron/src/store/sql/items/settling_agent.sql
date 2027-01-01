ItemsSettlingAgentRow | WITH waiting AS (
    SELECT items.thread_id FROM items INDEXED BY items_live_by_thread
    WHERE items.status IN ('running', 'awaiting_user') AND items.status = 'awaiting_user'
      AND (items.kind_type IS NOT 'question'
        OR EXISTS (SELECT 1 FROM runs WHERE runs.id = items.run_id AND runs.status = 'running'))
)
SELECT body, id, thread_id, position,
       EXISTS(SELECT 1 FROM waiting WHERE thread_id = ?2) AS is_waiting,
       EXISTS(SELECT 1 FROM items AS question INDEXED BY items_live_by_thread
              WHERE question.thread_id = ?2
                AND question.status IN ('running', 'awaiting_user') AND question.status = 'awaiting_user'
                AND question.kind_type = 'question') AS is_asking
FROM items WHERE id = ?1
