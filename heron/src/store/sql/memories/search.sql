RevisionRow | SELECT project_id, name, kind, description, body, updated_at, origin
FROM memory_revisions AS r
WHERE (project_id IS NULL OR project_id = ?1)
AND revision = (SELECT MAX(revision) FROM memory_revisions
                WHERE project_id IS r.project_id AND name = r.name)
