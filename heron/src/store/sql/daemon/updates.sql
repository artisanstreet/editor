ItemRow | SELECT body, id, thread_id, position
FROM items
WHERE thread_id = ?1 AND position > ?2 AND position < ?3
  AND run_id IS NULL AND status = 'done' AND kind_type = 'assistant_message'
  AND json_extract(body, '$.kind.phase') = 'final'
ORDER BY position DESC
LIMIT 12
