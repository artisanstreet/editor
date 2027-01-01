RootRow | SELECT position, rowid, work, run_id, kind_type FROM items
WHERE parent_id IS NULL AND thread_id=?1 AND position>=?2 AND (position>?2 OR rowid>?3) ORDER BY position, rowid LIMIT 1024
