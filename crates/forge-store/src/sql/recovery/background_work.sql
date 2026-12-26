WITH working AS NOT MATERIALIZED (
    SELECT id FROM threads WHERE json_extract(body, '$.background_work') = 1
)
SELECT id FROM working WHERE ?1 IS NULL
UNION ALL
SELECT id FROM working WHERE id = ?1;
