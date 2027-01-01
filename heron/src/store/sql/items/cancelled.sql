BodyRow | SELECT body FROM items
WHERE run_id=?1 AND status='cancelled'
  AND (kind_type IN ('agent','tool') OR kind_type IS NULL)
ORDER BY position
