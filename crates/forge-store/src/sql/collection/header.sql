SELECT c.bytes, c.lines, r.count
FROM (SELECT ?1 AS id) AS wanted
JOIN content AS c USING (id)
JOIN content_collections AS r ON r.content_id = c.id
