MaybeValueRow | SELECT cast(json_extract(body, '$.kind.label') as text) AS value FROM items INDEXED BY items_live_by_thread
WHERE thread_id = ?1 AND id != ?2 AND kind_type = 'agent'
  AND status IN ('running', 'awaiting_user')
  AND json_extract(body, '$.kind.label') IS NOT NULL
