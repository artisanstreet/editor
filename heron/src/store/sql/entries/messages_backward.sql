EntryRow | SELECT key, version, activity, item_id, run_id, parent_id, seq, status, created_at, updated_at, whole, entry
FROM entries INDEXED BY entries_messages
WHERE target=?3 AND parent_id IS NULL AND position>?1 AND position<?2 AND key>?4 AND key<?5 ORDER BY position DESC LIMIT ?6
