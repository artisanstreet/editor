IdRow | SELECT id FROM threads
WHERE ?1 IS NULL AND json_extract(body, '$.background_work') = 1
UNION ALL
SELECT id FROM threads
WHERE id = ?1
AND json_extract(body, '$.background_work') = 1
