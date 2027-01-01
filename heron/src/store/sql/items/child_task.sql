ItemsChildTaskRow | SELECT task.body, task.id, task.thread_id, task.position, child.body AS child
FROM threads AS child
LEFT JOIN items AS task ON task.id = json_extract(child.body, '$.spawned_by')
WHERE child.id = ?1
