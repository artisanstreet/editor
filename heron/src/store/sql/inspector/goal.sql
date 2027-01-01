InspectorGoalRow | SELECT cast(json_extract(i.body,'$.kind.kind.state') as text) AS state, json_quote(json_extract(i.body,'$.kind.text')) AS objective
FROM entries e INDEXED BY entries_notices CROSS JOIN items i INDEXED BY items_thread_position
    ON i.thread_id=?1 AND i.position=(e.key & ?4)
WHERE e.kind='notice' AND e.parent_id IS NULL AND e.key>?2 AND e.key<?3 AND (e.version<>?5 OR e.activity IS NOT NULL)
    AND json_extract(i.body,'$.kind.kind.type')='goal'
ORDER BY i.seq DESC LIMIT 1
