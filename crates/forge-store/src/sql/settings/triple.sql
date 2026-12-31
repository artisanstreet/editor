SELECT (SELECT value FROM kv WHERE key = ?1),
       (SELECT value FROM kv WHERE key = ?2),
       (SELECT value FROM kv WHERE key = ?3)
