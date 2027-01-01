FoundRow | SELECT EXISTS (
    SELECT 1 FROM memories
    WHERE name = ?2 AND (project_id = ?1 OR (?1 IS NULL AND project_id IS NULL))
) AS is_found
