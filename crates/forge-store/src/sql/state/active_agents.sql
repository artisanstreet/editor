SELECT count(*) FROM items
WHERE thread_id = ?1 AND kind_type = 'agent' AND status IN ('running', 'awaiting_user')
