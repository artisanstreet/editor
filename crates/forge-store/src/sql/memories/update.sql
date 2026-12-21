UPDATE memories
SET description = ?3, body = ?4, updated_at = ?5
WHERE project_id IS ?1 AND name = ?2
RETURNING kind
