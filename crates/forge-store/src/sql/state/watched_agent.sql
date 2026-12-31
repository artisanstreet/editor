SELECT task.body, task.id, task.thread_id, task.position, child.body,
       EXISTS(SELECT 1 FROM waiting WHERE thread_id = ?2)
FROM (SELECT 1)
LEFT JOIN items AS task ON task.id = ?1
LEFT JOIN threads AS child ON child.id = ?2
