SettingsSyncRow | WITH active AS NOT MATERIALIZED (
    SELECT rowid AS position, id, body
    FROM projects
    WHERE COALESCE(json_extract(body, '$.removed'), 0) = 0
)
SELECT key, value FROM kv WHERE key IN (SELECT value FROM json_each(?1))
UNION ALL
SELECT NULL, body FROM (SELECT body FROM active WHERE ?2 ORDER BY position)
UNION ALL
SELECT NULL, body FROM (
    SELECT body FROM active
    WHERE NOT ?2 AND id IN (SELECT project_id FROM memories WHERE project_id IS NOT NULL)
    ORDER BY position
)
