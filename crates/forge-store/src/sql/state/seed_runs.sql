SELECT body FROM (
    SELECT body, seq FROM runs
    WHERE status='running'
    ORDER BY rowid DESC
    LIMIT ?1
)
WHERE seq <= ?2
