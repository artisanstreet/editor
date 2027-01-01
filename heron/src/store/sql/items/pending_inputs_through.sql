PlacedItemRow | SELECT i.body, i.id, i.thread_id, i.position,
       i.status, i.run_id, i.parent_id, i.work, i.kind_type, i.outline, i.edit_added, i.edit_removed, n.no, i.rowid
FROM items AS i INDEXED BY items_pending_input
LEFT JOIN thread_numbers AS n ON n.thread_id = i.thread_id
WHERE i.thread_id=?1 AND i.position<=?2 AND i.status='running' AND i.kind_type='user_message'
