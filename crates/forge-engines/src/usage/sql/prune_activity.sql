WITH RECURSIVE engines(engine) AS (
    SELECT min(engine) FROM activity
    UNION ALL
    SELECT (SELECT min(engine) FROM activity WHERE engine > current.engine)
    FROM engines AS current WHERE current.engine IS NOT NULL
)
DELETE FROM activity WHERE engine IN engines AND at < ?1
