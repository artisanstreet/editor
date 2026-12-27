SELECT (SELECT value FROM kv WHERE key = 'global_prompt'),
       COALESCE(MAX(version), 0),
       (SELECT value FROM kv WHERE key = ?1)
FROM prompt_versions
