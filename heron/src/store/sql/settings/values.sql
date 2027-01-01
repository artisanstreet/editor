SettingRow | SELECT key, value FROM kv WHERE key IN (SELECT value FROM json_each(?1))
