RunsPageRow | SELECT cast(wanted.key as integer) AS key, r.body
FROM json_each(?2) AS wanted
LEFT JOIN runs AS r INDEXED BY runs_by_thread
    ON r.thread_id = ?1 AND r.id = wanted.value
