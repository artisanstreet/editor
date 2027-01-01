SettingsFourRow | SELECT (SELECT value FROM kv WHERE key = ?1) AS a,
       (SELECT value FROM kv WHERE key = ?2) AS b,
       (SELECT value FROM kv WHERE key = ?3) AS c,
       (SELECT value FROM kv WHERE key = ?4) AS d
