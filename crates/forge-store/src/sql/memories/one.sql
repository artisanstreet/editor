SELECT project_id, name, kind, description, body, updated_at
FROM memories
WHERE project_id IS ?1 AND name = ?2
