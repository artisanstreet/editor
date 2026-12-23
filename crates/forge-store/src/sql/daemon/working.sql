SELECT body, id, thread_id, position FROM items
WHERE thread_id = ?1 AND kind_type = 'agent' AND status IN ('running','awaiting_user')
  AND json_extract(body,'$.kind.thread') IS NOT NULL
ORDER BY status = 'awaiting_user' DESC, position DESC
LIMIT 8
