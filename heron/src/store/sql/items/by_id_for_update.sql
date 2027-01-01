RenewedItemRow | SELECT i.body, i.id, i.thread_id, i.position,
       i.status, i.run_id, i.parent_id, i.work, i.kind_type, i.outline, i.edit_added, i.edit_removed, n.no, i.rowid,
       i.native_id IS NOT ?2 AS value
FROM items AS i
LEFT JOIN thread_numbers AS n ON n.thread_id = i.thread_id
WHERE i.id = ?1
