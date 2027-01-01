PlacedItemRow | WITH live AS NOT MATERIALIZED (
    SELECT i.body, i.id, i.thread_id, i.position,
           i.status, i.run_id, i.parent_id, i.work, i.kind_type, i.outline, i.edit_added, i.edit_removed, n.no, i.rowid
    FROM items AS i
    LEFT JOIN thread_numbers AS n ON n.thread_id = i.thread_id
    WHERE i.status IN ('running','awaiting_user')
    AND i.kind_type != 'user_message'
)
SELECT body, id, thread_id, position, status, run_id, parent_id, work, kind_type, outline, edit_added, edit_removed, no, rowid FROM live WHERE ?1 IS NULL
UNION ALL
SELECT body, id, thread_id, position, status, run_id, parent_id, work, kind_type, outline, edit_added, edit_removed, no, rowid FROM live WHERE thread_id = ?1
ORDER BY position
