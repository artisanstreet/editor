ShapeRow | SELECT key, version, activity, item_id, run_id
FROM entries INDEXED BY entries_shape WHERE key>?1 AND key<?2 ORDER BY key DESC LIMIT ?3
