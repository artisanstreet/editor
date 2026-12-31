WITH waiting AS (
    SELECT thread_id FROM items INDEXED BY items_awaiting_position WHERE status='awaiting_user'
), workers AS NOT MATERIALIZED (
    SELECT t.id, t.body AS thread, p.body AS project,
        json_extract(t.body,'$.activity_seq') AS activity,
        COALESCE(json_extract(t.body,'$.archived'),0) AS archived
    FROM threads t
    JOIN projects p ON p.id=json_extract(t.body,'$.project_id')
    WHERE COALESCE(json_extract(p.body,'$.removed'),0)=0
      AND (:project IS NULL OR json_extract(t.body,'$.project_id')=:project)
      AND (:archived IS NULL OR COALESCE(json_extract(t.body,'$.archived'),0)=:archived)
      AND (:parent IS NULL OR json_extract(t.body,'$.parent_thread_id')=:parent)
      AND (:include_agents OR json_extract(t.body,'$.spawned_by') IS NULL)
      AND (:title='' OR instr(lower(COALESCE(json_extract(t.body,'$.title'),'')),lower(:title))>0
          OR instr(lower(json_extract(p.body,'$.name')),lower(:title))>0)
      AND (:before_id IS NULL OR (json_extract(t.body,'$.activity_seq'),t.id)<(:through,:before_id))
      AND (:worktree IS NULL OR json_extract(p.body,'$.path')=:worktree)
      AND (:unread IS NULL OR (COALESCE(json_extract(t.body,'$.marked_unread'),0)=1
          OR json_extract(t.body,'$.activity_seq')>json_extract(t.body,'$.read_seq'))=:unread)
), activity_floor AS (
    SELECT json_extract(body,'$.activity_seq') AS activity FROM threads
    WHERE COALESCE(json_extract(body,'$.archived'),0)=:archived
      AND json_extract(body,'$.activity_seq')<=:through
    ORDER BY json_extract(body,'$.activity_seq') DESC,id DESC
    LIMIT 1 OFFSET :window
), recent_workers AS MATERIALIZED (
    SELECT id, thread, project, activity FROM workers
    WHERE NOT :active AND :target IS NULL AND archived=:archived
      AND activity BETWEEN COALESCE((SELECT activity FROM activity_floor),0) AND :through
    ORDER BY activity DESC,id DESC LIMIT :limit
), listing AS MATERIALIZED (
    SELECT (SELECT count(*) FROM recent_workers)=:limit
        OR (:archived IS NOT NULL AND NOT EXISTS(SELECT 1 FROM activity_floor)) AS complete
    WHERE NOT :active AND :target IS NULL
), page AS (
    SELECT id, thread, project, activity FROM listing CROSS JOIN recent_workers WHERE complete
    UNION ALL
    SELECT id, thread, project, activity FROM listing CROSS JOIN workers WHERE NOT complete
    UNION ALL
    SELECT id, thread, project, activity FROM workers
    WHERE :active
      AND id IN (SELECT value FROM json_each(:live) UNION ALL SELECT thread_id FROM waiting)
      AND (:target IS NULL OR id=:target OR json_extract(thread,'$.spawned_by')=:target)
    UNION ALL
    SELECT id, thread, project, activity FROM workers
    WHERE NOT :active AND :target IS NOT NULL
      AND id IN (SELECT :target UNION ALL SELECT id FROM threads WHERE json_extract(body,'$.spawned_by')=:target)
    ORDER BY activity DESC,id DESC LIMIT :limit
)
SELECT thread, project,
    (SELECT r.body FROM runs r WHERE r.thread_id=page.id ORDER BY r.seq DESC LIMIT 1),
    id IN (SELECT thread_id FROM waiting)
FROM page
ORDER BY activity DESC,id DESC;
