CountRow | SELECT CASE WHEN ?1 IS NULL
    THEN (SELECT COUNT(*) FROM memories WHERE project_id IS NULL)
    ELSE (SELECT COUNT(*) FROM memories WHERE project_id = ?1)
END AS count
