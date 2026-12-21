SELECT EXISTS(SELECT 1 FROM threads WHERE id = ?1 AND seq <= ?2)
    AND NOT EXISTS(SELECT 1 FROM items WHERE thread_id = ?1 AND seq > ?2)
    AND NOT EXISTS(SELECT 1 FROM runs WHERE thread_id = ?1 AND seq > ?2)
