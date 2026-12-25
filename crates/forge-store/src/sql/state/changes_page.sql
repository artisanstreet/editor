SELECT seq, 'project' AS kind, id FROM projects WHERE seq > ?1 AND seq <= ?2
UNION ALL SELECT seq, 'thread', id FROM threads WHERE seq > ?1 AND seq <= ?2
UNION ALL SELECT seq, 'thread_removed', id FROM removed_threads WHERE seq > ?1 AND seq <= ?2
UNION ALL SELECT seq, 'item', id FROM items WHERE seq > ?1 AND seq <= ?2
UNION ALL SELECT seq, 'run', id FROM runs WHERE seq > ?1 AND seq <= ?2
UNION ALL SELECT seq, 'setting', key FROM kv WHERE seq > ?1 AND seq <= ?2
ORDER BY seq LIMIT ?3
