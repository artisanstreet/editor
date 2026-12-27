SELECT requested.key, child.body
FROM json_each(?1) AS requested
JOIN threads AS child ON child.id = requested.value
