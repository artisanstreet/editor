SELECT COALESCE(MAX(seq),0) FROM kv WHERE key = ?1 AND value = 'true'
