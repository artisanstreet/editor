IdRow | SELECT a.id FROM items a JOIN threads t ON t.id=json_extract(a.body,'$.kind.thread')
WHERE a.kind_type='agent' AND a.thread_id LIKE 'daemon-%'
  AND a.status IN ('running','awaiting_user') AND json_extract(t.body,'$.project_id')=cast(?1 as text)
