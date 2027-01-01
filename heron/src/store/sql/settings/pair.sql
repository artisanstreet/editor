SettingsPairRow | SELECT (SELECT value FROM kv WHERE key = ?1) AS a,
       (SELECT value FROM kv WHERE key = ?2) AS b
