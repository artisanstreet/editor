IdBodyRow | SELECT id, body FROM runs WHERE status = 'running'
AND (?1 IS NULL OR thread_id = ?1)
