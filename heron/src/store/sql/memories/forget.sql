MemoriesUpdateRow | DELETE FROM memories
WHERE name = ?2 AND (project_id = ?1 OR (?1 IS NULL AND project_id IS NULL))
RETURNING kind
