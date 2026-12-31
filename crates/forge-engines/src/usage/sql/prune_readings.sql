WITH RECURSIVE engines(engine) AS (
    SELECT min(engine) FROM readings
    UNION ALL
    SELECT (SELECT min(engine) FROM readings WHERE engine > current.engine)
    FROM engines AS current WHERE current.engine IS NOT NULL
), windows(engine, window_key) AS (
    SELECT engine, (SELECT min(window_key) FROM readings WHERE engine = e.engine)
    FROM engines AS e WHERE engine IS NOT NULL
    UNION ALL
    SELECT engine, (
        SELECT min(window_key) FROM readings
        WHERE engine = current.engine AND window_key > current.window_key
    )
    FROM windows AS current WHERE window_key IS NOT NULL
)
DELETE FROM readings WHERE (engine, window_key) IN windows AND at < ?1