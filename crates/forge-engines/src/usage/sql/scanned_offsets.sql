SELECT paths.key, scanned.offset
FROM json_each(?1) AS paths
JOIN scanned ON scanned.path = paths.value
