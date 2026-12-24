SELECT project_id, name, kind, description, updated_at
FROM memories
ORDER BY project_id IS NOT NULL, project_id, name
