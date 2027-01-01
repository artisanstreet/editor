ItemsAgentTargetsRow | SELECT id, cast(json_extract(body,'$.kind.agent_id') as text) AS address
FROM items
WHERE thread_id=?1 AND kind_type='agent'
  AND json_extract(body,'$.kind.agent_id') IN (SELECT value FROM json_each(?2))
ORDER BY position DESC
