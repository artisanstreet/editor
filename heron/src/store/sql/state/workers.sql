WorkerRow | WITH waiting AS (
    SELECT thread_id FROM items INDEXED BY items_awaiting_position WHERE status='awaiting_user'
), workers AS NOT MATERIALIZED (
    SELECT t.id, t.body AS thread, p.body AS project,
        json_extract(t.body,'$.activity_seq') AS activity,
        COALESCE(json_extract(t.body,'$.archived'),0) AS archived
    FROM threads t
    JOIN projects p ON p.id=json_extract(t.body,'$.project_id')
    WHERE COALESCE(json_extract(p.body,'$.removed'),0)=0
      AND (cast(?1 as text) IS NULL OR json_extract(t.body,'$.project_id')=?1)
      AND (cast(?6 as integer) IS NULL OR COALESCE(json_extract(t.body,'$.archived'),0)=?6)
      AND (cast(?2 as text) IS NULL OR json_extract(t.body,'$.parent_thread_id')=?2)
      AND (?3 OR json_extract(t.body,'$.spawned_by') IS NULL)
      AND (cast(?7 as text)='' OR instr(lower(COALESCE(json_extract(t.body,'$.title'),'')),lower(?7))>0
          OR instr(lower(json_extract(p.body,'$.name')),lower(?7))>0)
      AND (cast(?10 as text) IS NULL OR json_extract(t.body,'$.activity_seq')<cast(?9 as integer) OR (json_extract(t.body,'$.activity_seq')=cast(?9 as integer) AND t.id<?10))
      AND (cast(?11 as text) IS NULL OR json_extract(p.body,'$.path')=?11)
      AND (cast(?12 as integer) IS NULL OR cast((COALESCE(json_extract(t.body,'$.marked_unread'),0)=1
          OR json_extract(t.body,'$.activity_seq')>json_extract(t.body,'$.read_seq')) as integer)=?12)
), activity_floor AS (
    SELECT json_extract(body,'$.activity_seq') AS activity FROM threads
    WHERE COALESCE(json_extract(body,'$.archived'),0)=?6
      AND json_extract(body,'$.activity_seq')<=cast(?9 as integer)
    ORDER BY json_extract(body,'$.activity_seq') DESC,id DESC
    LIMIT 1 OFFSET ?13
), recent_workers AS MATERIALIZED (
    SELECT id, thread, project, activity FROM workers
    WHERE NOT ?4 AND cast(?8 as text)='' AND archived=?6
      AND activity BETWEEN COALESCE((SELECT activity FROM activity_floor),0) AND cast(?9 as integer)
    ORDER BY activity DESC,id DESC LIMIT ?14
), listing AS MATERIALIZED (
    SELECT (SELECT count(*) FROM recent_workers)=?14
        OR (cast(?6 as integer) IS NOT NULL AND NOT EXISTS(SELECT 1 FROM activity_floor)) AS complete
    WHERE NOT ?4 AND cast(?8 as text)=''
), page AS (
    SELECT id, thread, project, activity FROM listing CROSS JOIN recent_workers WHERE complete
    UNION ALL
    SELECT id, thread, project, activity FROM listing CROSS JOIN workers WHERE NOT complete
    UNION ALL
    SELECT id, thread, project, activity FROM workers
    WHERE ?4
      AND id IN (SELECT value FROM json_each(?5) UNION ALL SELECT thread_id FROM waiting)
      AND (cast(?8 as text)='' OR id=?8 OR json_extract(thread,'$.spawned_by')=?8)
    UNION ALL
    SELECT id, thread, project, activity FROM workers
    WHERE NOT ?4 AND cast(?8 as text)<>''
      AND id IN (SELECT ?8 UNION ALL SELECT id FROM threads WHERE json_extract(body,'$.spawned_by')=?8)
    ORDER BY activity DESC,id DESC LIMIT ?14
)
SELECT thread, project,
    (SELECT r.body FROM runs r WHERE r.thread_id=page.id ORDER BY r.seq DESC LIMIT 1) AS latest_run,
    id IN (SELECT thread_id FROM waiting) AS is_waiting
FROM page
ORDER BY activity DESC,id DESC
