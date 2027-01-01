StateChildContextRow | WITH waiting AS (
    SELECT items.thread_id FROM items INDEXED BY items_live_by_thread
    WHERE items.status IN ('running', 'awaiting_user') AND items.status = 'awaiting_user'
      AND (items.kind_type IS NOT 'question'
        OR EXISTS (SELECT 1 FROM runs WHERE runs.id = items.run_id AND runs.status = 'running'))
)
SELECT (SELECT body FROM threads WHERE id = ?1) AS body,
       EXISTS(SELECT 1 FROM waiting WHERE thread_id = ?1) AS is_waiting
