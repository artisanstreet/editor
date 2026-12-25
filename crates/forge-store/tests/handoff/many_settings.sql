WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < ?2)
INSERT INTO kv (key, seq, value) SELECT 'peer-' || n, ?1 + n, n FROM numbers
