SELECT thread_id, position, work, run_id, kind_type FROM items WHERE parent_id IS NULL AND thread_id=?1 ORDER BY position
