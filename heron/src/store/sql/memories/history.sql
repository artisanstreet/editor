RevisionRow | SELECT project_id, name, kind, description, body, updated_at, origin
FROM memory_revisions WHERE project_id IS ?1 AND name = ?2
ORDER BY revision DESC
