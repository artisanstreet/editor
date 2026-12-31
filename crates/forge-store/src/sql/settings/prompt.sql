SELECT (SELECT value FROM kv WHERE key = 'global_prompt'), COALESCE(MAX(version), 0)
FROM prompt_versions
