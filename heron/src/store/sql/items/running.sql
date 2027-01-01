ItemsRunningRow | SELECT body, id, thread_id FROM items INDEXED BY items_live
WHERE status IN ('running','awaiting_user') AND status='running'
  AND parent_id IS NULL
  AND (kind_type IN ('tool','agent') OR kind_type IS NULL)
  AND thread_id IS NOT ?1
