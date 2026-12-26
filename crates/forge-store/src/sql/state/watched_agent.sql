SELECT task.body, task.id, task.thread_id, task.position, child.body
FROM (SELECT ?1 AS task_id, ?2 AS child_id) requested
LEFT JOIN items AS task ON task.id = requested.task_id
LEFT JOIN threads AS child ON child.id = requested.child_id
