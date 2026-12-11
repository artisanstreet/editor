SELECT id FROM threads WHERE json_extract(body, '$.background_work') = 1
AND (?1 IS NULL OR id IN (SELECT value FROM json_each(?1)));
