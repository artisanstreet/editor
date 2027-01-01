ParkedItemRow | SELECT i.body, i.id, i.thread_id, i.position,
       i.status, i.run_id, i.parent_id, i.work, i.kind_type, i.outline, i.edit_added, i.edit_removed, n.no, i.rowid, i.native_id
FROM items AS i INDEXED BY items_live_by_thread
LEFT JOIN thread_numbers AS n ON n.thread_id = i.thread_id
WHERE i.thread_id=?1 AND i.status IN ('running','awaiting_user')
  AND i.native_id IN (SELECT value FROM json_each(?2))
ORDER BY i.position
