StateActivityRow | WITH changed(id) AS (
    SELECT id FROM threads WHERE seq > ?1
    UNION ALL SELECT thread_id FROM items WHERE seq > ?1
    UNION ALL SELECT thread_id FROM runs WHERE seq > ?1
    UNION ALL SELECT id FROM removed_threads WHERE seq > ?1
), questions AS (
    SELECT thread_id, count(*) AS total
    FROM items INDEXED BY items_awaiting_position
    WHERE status = 'awaiting_user'
    GROUP BY thread_id
), candidates(id, body, questions, running) AS (
    SELECT t.id, t.body, COALESCE(q.total, 0),
           t.id IN (SELECT thread_id FROM runs WHERE status = 'running')
    FROM threads t
    LEFT JOIN questions q ON q.thread_id = t.id
    WHERE ?1 IS NULL AND COALESCE(json_extract(t.body, '$.archived'), 0) = 0
    UNION ALL
    SELECT c.id, t.body,
           (SELECT count(*) FILTER (WHERE status = 'awaiting_user')
            FROM items INDEXED BY items_live_by_thread
            WHERE thread_id = c.id AND status IN ('running', 'awaiting_user')),
           EXISTS(SELECT 1 FROM runs INDEXED BY runs_thread
                  WHERE thread_id = c.id AND status = 'running'
                    AND rowid BETWEEN (SELECT min(rowid) FROM runs INDEXED BY runs_status WHERE status = 'running')
                                  AND (SELECT max(rowid) FROM runs INDEXED BY runs_status WHERE status = 'running'))
    FROM (SELECT DISTINCT id FROM changed) c
    LEFT JOIN threads t ON t.id = c.id
    WHERE ?1 IS NOT NULL
), activity AS (
    SELECT id, questions,
           json_extract(body, '$.project_id') IN (
               SELECT id FROM projects WHERE COALESCE(json_extract(body, '$.removed'), 0) = 0
           ) AND COALESCE(json_extract(body, '$.archived'), 0) = 0
             AND json_extract(body, '$.parent_thread_id') IS NULL AS visible,
           COALESCE(json_extract(body, '$.marked_unread'), 0) = 1
               OR json_extract(body, '$.activity_seq') > COALESCE(json_extract(body, '$.read_seq'), 0) AS unread,
           COALESCE(json_extract(body, '$.settled_seq'), 0) > 0
               AND json_extract(body, '$.settled_seq') >= json_extract(body, '$.activity_seq') AS settled,
           json_extract(body, '$.parked_until') IS NOT NULL AS parked,
           COALESCE(json_extract(body, '$.background_work'), 0) = 1 OR running AS working
    FROM candidates
)
SELECT id, visible IS TRUE AS is_visible, unread IS TRUE AS is_unread, working AS is_working, questions,
       (unread AND NOT working AND NOT settled AND NOT parked AND questions = 0) IS TRUE AS is_stopped
FROM activity
WHERE ?1 IS NOT NULL OR unread OR working OR questions > 0
