ValueRow2 | SELECT coalesce(max(seq), 0) AS value FROM (
SELECT max(seq) AS seq FROM projects UNION ALL
SELECT max(seq) FROM threads UNION ALL
SELECT max(seq) FROM items UNION ALL
SELECT max(seq) FROM runs UNION ALL
SELECT max(seq) FROM removed_threads UNION ALL
SELECT max(seq) FROM kv)
HAVING NOT EXISTS(SELECT 1 FROM database_rollbacks WHERE id = 1)
    AND EXISTS(SELECT 1 FROM threads WHERE id = ?1)
    AND NOT EXISTS(SELECT 1 FROM items WHERE thread_id = ?1 AND seq > ?2)
    AND NOT EXISTS(SELECT 1 FROM runs WHERE thread_id = ?1 AND seq > ?2)
