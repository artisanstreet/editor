SELECT key, value FROM kv WHERE key IN (SELECT value FROM json_each(?1))
UNION ALL
SELECT NULL, body FROM (
    SELECT body FROM projects WHERE COALESCE(json_extract(body, '$.removed'), 0) = 0 ORDER BY rowid
)
