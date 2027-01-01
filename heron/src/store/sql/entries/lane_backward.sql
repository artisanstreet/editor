EntryRow | SELECT key, version, activity, item_id, run_id, parent_id, seq, status, created_at, updated_at, whole, entry
FROM entries WHERE key>?1 AND key<?2 ORDER BY key DESC LIMIT ?3
