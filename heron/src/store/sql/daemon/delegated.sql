DaemonDelegatedRow | SELECT task.body, task.id, task.thread_id, task.position, child.body AS child
FROM items AS task INDEXED BY items_live_by_thread
JOIN threads AS child ON child.id = json_extract(task.body,'$.kind.thread')
JOIN threads AS project ON project.id = ?2
WHERE task.thread_id = ?1 AND task.kind_type = 'agent' AND task.status IN ('running','awaiting_user')
  AND json_extract(task.body,'$.kind.machine') IS NULL
  AND json_extract(child.body,'$.parent_thread_id') = ?1
  AND json_extract(child.body,'$.spawned_by') = task.id
  AND json_extract(child.body,'$.project_id') = json_extract(project.body,'$.project_id')
  AND COALESCE(json_extract(child.body,'$.archived'),0) = 0
ORDER BY task.position DESC
