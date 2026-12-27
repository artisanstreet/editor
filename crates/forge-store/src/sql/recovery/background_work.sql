SELECT id FROM threads
WHERE ?1 IS NULL AND json_extract(body, '$.background_work') = 1
UNION ALL
SELECT id FROM threads
WHERE ?1 IS NOT NULL AND id IN (SELECT value FROM json_each(?1))
AND json_extract(body, '$.background_work') = 1;
