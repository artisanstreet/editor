SELECT body
FROM items
WHERE thread_id = ?1 AND position < ?2 AND status = 'done'
  AND ((kind_type = 'user_message' AND json_extract(body,'$.kind.from_agent') IS NULL)
       OR (kind_type = 'assistant_message' AND id NOT LIKE 'ack-%' AND json_extract(body,'$.kind.phase') = 'final'))
ORDER BY position DESC
LIMIT ?3
