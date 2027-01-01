ItemsMessageTargetRow | SELECT i.body, i.id, i.thread_id, i.position, t.body AS thread,
       CASE WHEN i.id IS NULL THEN (SELECT no FROM thread_numbers WHERE thread_id = t.id) END AS no
FROM threads t
LEFT JOIN items i ON i.id = ?2
WHERE t.id = ?1
