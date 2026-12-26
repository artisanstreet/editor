SELECT s.bytes, s.lines, m.id, m.bytes, m.lines, i.leaf_count
FROM (SELECT ?1 AS source_id, ?2 AS version, ?3 AS format) AS wanted
JOIN source_indexes AS i USING (source_id, version, format)
JOIN content AS s ON s.id = i.source_id
JOIN content AS m ON m.id = i.metadata_id
