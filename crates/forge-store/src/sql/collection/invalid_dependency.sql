SELECT MIN(child.value)
FROM json_each(?1) AS child
WHERE child.value = ?2
   OR NOT EXISTS (SELECT 1 FROM content WHERE id = child.value)
