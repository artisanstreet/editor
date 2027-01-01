SpokenRow | SELECT body, id, thread_id, position, cast(CASE WHEN kind_type = 'assistant_message' AND run_id IS NOT NULL
    THEN coalesce((SELECT json_extract(runs.body, '$.input_cutoff') FROM runs WHERE runs.id = items.run_id), position)
    ELSE position END as integer) AS spoken_at
FROM items
WHERE thread_id = ?1 AND position < ?2 AND status = 'done'
  AND ((kind_type = 'user_message' AND json_extract(body,'$.kind.from_agent') IS NULL)
       OR (kind_type = 'assistant_message' AND id NOT LIKE 'ack-%' AND json_extract(body,'$.kind.phase') = 'final'))
ORDER BY position DESC
LIMIT ?3
