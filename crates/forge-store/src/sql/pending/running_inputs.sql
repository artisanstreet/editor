SELECT body, id, thread_id, position FROM ready_inputs WHERE thread_id=?1 ORDER BY position LIMIT 32
