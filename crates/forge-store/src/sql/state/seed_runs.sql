SELECT CASE WHEN seq <= ?2 THEN body END
FROM runs
WHERE status='running'
ORDER BY rowid DESC
LIMIT ?1
