SELECT task.body, task.id, task.thread_id, task.position, child.body,
       EXISTS(SELECT 1 FROM waiting WHERE thread_id = json_extract(child.body, '$.id'))
FROM threads AS child
LEFT JOIN items AS task ON task.id = json_extract(child.body, '$.spawned_by')
WHERE json_extract(child.body, '$.parent_thread_id') = ?1
  AND json_extract(child.body, '$.spawned_by') IS NOT NULL
ORDER BY child.seq
