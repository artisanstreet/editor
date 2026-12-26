SELECT body, NULL AS id, NULL AS thread_id, NULL AS position, seq, 'project' AS kind
FROM projects WHERE seq > ?1 AND seq <= ?2
UNION ALL SELECT body, NULL, NULL, NULL, seq, 'thread' FROM threads WHERE seq > ?1 AND seq <= ?2
UNION ALL SELECT NULL, id, NULL, NULL, seq, 'thread_removed' FROM removed_threads WHERE seq > ?1 AND seq <= ?2
UNION ALL SELECT body, id, thread_id, position, seq, 'item' FROM items WHERE seq > ?1 AND seq <= ?2
UNION ALL SELECT body, NULL, NULL, NULL, seq, 'run' FROM runs WHERE seq > ?1 AND seq <= ?2
UNION ALL SELECT value, key, NULL, NULL, seq, 'setting' FROM kv WHERE seq > ?1 AND seq <= ?2
ORDER BY seq LIMIT ?3
