MemoryRow | SELECT project_id, name, kind, description, body, updated_at
FROM memories
WHERE name = ?2 AND (project_id = ?1 OR (?1 IS NULL AND project_id IS NULL))
