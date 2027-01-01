MemoryNameRow | SELECT project_id, name, kind, description, body
FROM memories
WHERE project_id IS NULL
