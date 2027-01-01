SourcesIndexHeaderRow | SELECT s.bytes, s.lines, m.id AS metadata_id, m.bytes AS metadata_bytes, m.lines AS metadata_lines, i.leaf_count
FROM content s
LEFT JOIN source_indexes i ON i.source_id=s.id AND i.version=?2 AND i.format=?3
LEFT JOIN content m ON m.id=i.metadata_id
WHERE s.id=?1
