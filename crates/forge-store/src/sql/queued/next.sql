SELECT body FROM queued_messages WHERE thread_id = ?1 ORDER BY no LIMIT 1
