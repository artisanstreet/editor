DaemonPreferencesRow | SELECT key, value, seq FROM kv WHERE key IN (SELECT value FROM json_each(?1))
