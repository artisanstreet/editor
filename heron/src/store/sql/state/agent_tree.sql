IdRow | WITH RECURSIVE tree(id) AS (
    SELECT ?1
    UNION
    SELECT threads.id
    FROM threads
    JOIN tree ON json_extract(threads.body, '$.parent_thread_id') = tree.id
    WHERE json_extract(threads.body, '$.spawned_by') IS NOT NULL
)
SELECT id FROM tree
