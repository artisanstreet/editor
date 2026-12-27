SELECT EXISTS(SELECT 1 FROM waiting WHERE thread_id = ?1)
