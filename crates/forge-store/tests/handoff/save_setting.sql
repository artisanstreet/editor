INSERT INTO kv (key, seq, value) VALUES ('theirs', ?1, ?2)
ON CONFLICT (key) DO UPDATE SET seq = excluded.seq, value = excluded.value
