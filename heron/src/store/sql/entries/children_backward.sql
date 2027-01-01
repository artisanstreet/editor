EntryRow | SELECT key, version, activity, item_id, run_id, parent_id, seq, status, created_at, updated_at, whole, entry
FROM entries INDEXED BY entries_children WHERE parent_id=?3 AND key>?1 AND key<?2 ORDER BY key DESC LIMIT ?4
