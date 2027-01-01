MemoriesIndexRow | SELECT project_id, name, kind, description FROM memories WHERE project_id IS NULL
UNION ALL
SELECT project_id, name, kind, description FROM memories WHERE project_id = ?1
ORDER BY project_id, kind, name
