SELECT (SELECT body FROM threads WHERE id = ?1),
       EXISTS(SELECT 1 FROM waiting WHERE thread_id = ?1)
