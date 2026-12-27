SELECT i.body, i.id, i.thread_id, i.position,
       i.status, i.run_id, i.parent_id, i.work, i.kind_type, i.outline, i.edit_added, i.edit_removed, n.no, i.rowid
FROM items AS i
LEFT JOIN thread_numbers AS n ON n.thread_id = i.thread_id
WHERE i.status IN ('running','awaiting_user')
AND i.kind_type != 'user_message'
AND (?1 IS NULL OR i.thread_id IN (SELECT value FROM json_each(?1)))
ORDER BY i.position;
