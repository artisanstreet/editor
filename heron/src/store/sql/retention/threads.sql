InactiveRow | WITH parents_of_recent_threads AS (
    SELECT json_extract(body, '$.parent_thread_id') FROM threads
    WHERE COALESCE(json_extract(body, '$.updated_at'), 0) > cast(?1 as integer)
      AND json_extract(body, '$.parent_thread_id') IS NOT NULL
)
SELECT t.id,
       cast(json_extract(t.body, '$.parent_thread_id') as text) AS parent,
       MAX(COALESCE(json_extract(t.body, '$.activity_at'), 0),
           COALESCE(json_extract(t.body, '$.created_at'), 0)) <= ?1
       AND json_extract(t.body, '$.parked_until') IS NULL
       AND t.id NOT IN parents_of_recent_threads
       AND NOT EXISTS (
           SELECT 1 FROM threads p
           WHERE p.id = json_extract(t.body, '$.parent_thread_id')
             AND COALESCE(json_extract(p.body, '$.updated_at'), 0) > ?1
       )
       AND t.id NOT IN (SELECT thread_id FROM runs WHERE status = 'running')
       AND t.id NOT IN (SELECT thread_id FROM items WHERE status IN ('running', 'awaiting_user'))
       AND t.id NOT IN (SELECT thread_id FROM continues)
       AND NOT EXISTS (SELECT 1 FROM drafts d WHERE d.scope = 'thread:' || t.id AND d.body <> 'null')
       AND NOT EXISTS (SELECT 1 FROM queued_messages q WHERE q.thread_id = t.id) AS is_inactive
FROM threads t
WHERE COALESCE(json_extract(t.body, '$.updated_at'), 0) <= ?1
