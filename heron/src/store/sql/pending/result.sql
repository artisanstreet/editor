PendingResultRow | SELECT p.body AS project, cast(CASE WHEN NOT EXISTS (
    SELECT 1 FROM items INDEXED BY items_live_by_thread
    WHERE thread_id = ?1 AND status IN ('running', 'awaiting_user') AND status = 'awaiting_user'
) THEN (
    SELECT body FROM runs WHERE thread_id = ?1 ORDER BY rowid DESC LIMIT 1
) END as text) AS run
FROM projects AS p WHERE p.id = ?2
