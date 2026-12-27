SELECT id, json_extract(body,'$.kind.agent_id') AS address
FROM items
WHERE thread_id=?1 AND kind_type='agent'
  AND address IN (SELECT value FROM json_each(?2))
ORDER BY position DESC
