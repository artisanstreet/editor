PlacedItemRow | SELECT i.body, i.id, i.thread_id, i.position,
       i.status, i.run_id, i.parent_id, i.work, i.kind_type, i.outline, i.edit_added, i.edit_removed, n.no, i.rowid
FROM items AS i
LEFT JOIN thread_numbers AS n ON n.thread_id = i.thread_id
WHERE i.thread_id=?1 AND i.parent_id IS NULL
    AND i.kind_type='user_message' AND i.status='cancelled'
    AND i.position > (SELECT coalesce(max(position), 0) FROM items
        WHERE thread_id=?1 AND parent_id IS NULL
        AND kind_type='user_message' AND status!='cancelled')
    ORDER BY i.position
