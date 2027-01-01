RunsChildLaunchRow | SELECT thread_id = ?1 AS is_own, body
FROM runs
WHERE rowid = coalesce(
    (SELECT rowid FROM runs WHERE thread_id = ?1 ORDER BY rowid DESC LIMIT 1),
    (SELECT rowid FROM runs WHERE thread_id = ?2 ORDER BY rowid DESC LIMIT 1)
)
