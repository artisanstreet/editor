SELECT id, body -> '$.kind.thread', body -> '$.kind.machine', body -> '$.status'
FROM items
WHERE kind_type='agent' AND status IN ('running','awaiting_user')
  AND json_extract(body,'$.kind.type')='agent'
  AND json_extract(body,'$.kind.thread') IS NOT NULL
  AND json_extract(body,'$.kind.machine') IS NOT NULL
