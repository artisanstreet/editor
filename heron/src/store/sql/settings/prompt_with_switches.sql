SettingsPromptWithSwitchesRow | SELECT (SELECT value FROM kv WHERE key = 'global_prompt') AS text,
       COALESCE(MAX(version), 0) AS version,
       (SELECT value FROM kv WHERE key = ?1) AS a,
       (SELECT value FROM kv WHERE key = ?2) AS b
FROM prompt_versions
