SettingsPromptRow | SELECT (SELECT value FROM kv WHERE key = 'global_prompt') AS text, COALESCE(MAX(version), 0) AS version
FROM prompt_versions
