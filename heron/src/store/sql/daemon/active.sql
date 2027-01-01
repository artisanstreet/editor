FoundRow | SELECT EXISTS(
    SELECT 1 FROM runs AS active INDEXED BY runs_status
    CROSS JOIN threads AS thread ON thread.id = active.thread_id
    WHERE active.status = 'running' AND json_extract(thread.body, '$.project_id') = cast(?1 as text)
    UNION ALL
    SELECT 1 FROM (
        SELECT DISTINCT thread_id FROM items INDEXED BY items_live_by_thread
        WHERE status IN ('running', 'awaiting_user')
    ) AS active
    CROSS JOIN threads AS thread ON thread.id = active.thread_id
    WHERE json_extract(thread.body, '$.project_id') = ?1
) AS is_found
