MaybeBodyRow | SELECT cast(CASE WHEN seq <= ?2 THEN body END as text) AS body
FROM runs
WHERE status='running'
ORDER BY rowid DESC
LIMIT ?1
