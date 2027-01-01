InspectorMetadataRow | WITH target(thread_id) AS (VALUES (?1))
SELECT MAX(COALESCE((SELECT MAX(seq) FROM items WHERE thread_id=?1),0),
           COALESCE((SELECT MAX(seq) FROM runs WHERE thread_id=?1),0)) AS revision,
       COALESCE(o.revision,0) AS outline_revision, n.no, e.added, e.removed
FROM target
LEFT JOIN outline_revisions o USING (thread_id)
LEFT JOIN thread_numbers n USING (thread_id)
LEFT JOIN thread_edit_totals e ON e.thread_id=target.thread_id AND e.operations>0
