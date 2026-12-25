SELECT body
FROM threads
WHERE json_extract(body,'$.project_id') = ?1
  AND (id IN (SELECT thread_id FROM runs WHERE status = 'running')
       OR id IN (SELECT thread_id FROM items WHERE status IN ('running', 'awaiting_user')))
