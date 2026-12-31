SELECT body,
       (SELECT body FROM runs WHERE thread_id = ?1 ORDER BY rowid DESC LIMIT 1)
FROM threads
WHERE id = ?1
