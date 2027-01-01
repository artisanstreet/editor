MemoriesUpdateRow | UPDATE memories
SET description = ?3, body = ?4, updated_at = ?5
WHERE name = ?2 AND (project_id = ?1 OR (?1 IS NULL AND project_id IS NULL))
RETURNING kind
