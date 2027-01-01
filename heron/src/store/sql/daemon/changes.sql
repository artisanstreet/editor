SpokenRow | SELECT body, id, thread_id, position, cast(CASE WHEN kind_type = 'assistant_message' AND run_id IS NOT NULL
    THEN coalesce((SELECT json_extract(runs.body, '$.input_cutoff') FROM runs WHERE runs.id = items.run_id), position)
    ELSE position END as integer) AS spoken_at
FROM items
WHERE seq > ?1 AND seq <= ?2
  AND ((kind_type = 'assistant_message' AND thread_id LIKE 'daemon-%' AND status = 'done' AND json_extract(body,'$.kind.phase') = 'final' AND id NOT LIKE 'ack-%')
       OR (kind_type = 'tool' AND status IN ('done', 'failed') AND json_extract(body,'$.kind.tool.kind') = 'shell'))
ORDER BY seq
LIMIT ?3
