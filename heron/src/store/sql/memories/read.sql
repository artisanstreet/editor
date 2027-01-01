MemoryRow | SELECT project_id, name, kind, description, body, updated_at
FROM memories
WHERE name = ?2 AND (project_id IS NULL OR project_id = ?1)
ORDER BY project_id IS NOT NULL
