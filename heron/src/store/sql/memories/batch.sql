MemoriesBatchRow | SELECT m.project_id, m.name, m.kind, m.description, m.body, m.updated_at, cast(names.key as integer) AS key
FROM json_each(?2) AS names CROSS JOIN memories AS m
WHERE m.project_id IS NULL AND m.name = names.value
UNION ALL
SELECT m.project_id, m.name, m.kind, m.description, m.body, m.updated_at, cast(names.key as integer) AS key
FROM json_each(?2) AS names CROSS JOIN memories AS m
WHERE m.project_id = ?1 AND m.name = names.value
