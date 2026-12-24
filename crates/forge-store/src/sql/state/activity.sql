WITH questions AS (
    SELECT thread_id, count(*) AS total
    FROM items INDEXED BY items_awaiting_position
    WHERE status = 'awaiting_user'
    GROUP BY thread_id
), visible AS (
    SELECT t.id,
           COALESCE(q.total, 0) AS questions,
           COALESCE(json_extract(t.body, '$.marked_unread'), 0) = 1
               OR json_extract(t.body, '$.activity_seq') > COALESCE(json_extract(t.body, '$.read_seq'), 0) AS unread,
           COALESCE(json_extract(t.body, '$.settled_seq'), 0) > 0
               AND json_extract(t.body, '$.settled_seq') >= json_extract(t.body, '$.activity_seq') AS settled,
           json_extract(t.body, '$.parked_until') IS NOT NULL AS parked,
           COALESCE(json_extract(t.body, '$.background_work'), 0) = 1
               OR t.id IN (SELECT thread_id FROM runs WHERE status = 'running') AS working
    FROM threads t
    JOIN projects p ON p.id = json_extract(t.body, '$.project_id')
    LEFT JOIN questions q ON q.thread_id = t.id
    WHERE COALESCE(json_extract(p.body, '$.removed'), 0) = 0
      AND COALESCE(json_extract(t.body, '$.archived'), 0) = 0
      AND json_extract(t.body, '$.parent_thread_id') IS NULL
)
SELECT count(*) FILTER (WHERE unread),
       count(*) FILTER (WHERE working),
       COALESCE(sum(questions), 0),
       count(*) FILTER (WHERE unread AND NOT working AND NOT settled AND NOT parked AND questions = 0)
FROM visible
