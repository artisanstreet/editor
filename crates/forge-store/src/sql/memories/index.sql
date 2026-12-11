SELECT project_id, name, kind, description
FROM memories
WHERE project_id IS NULL OR project_id = ?1
ORDER BY project_id IS NOT NULL, kind, name
