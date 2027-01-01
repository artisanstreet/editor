FoundRow | SELECT EXISTS (
    SELECT 1 FROM items WHERE seq > ?1
    UNION ALL SELECT 1 FROM threads WHERE seq > ?1
    UNION ALL SELECT 1 FROM runs WHERE seq > ?1
    UNION ALL SELECT 1 FROM removed_threads WHERE seq > ?1
    UNION ALL SELECT 1 FROM projects WHERE seq > ?1
    UNION ALL SELECT 1 FROM kv WHERE seq > ?1
    LIMIT 1 OFFSET ?2
) AS is_found
