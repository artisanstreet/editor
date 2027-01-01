CollectionRecordsRow | SELECT ordinal,start,"end" AS stop FROM content_records WHERE content_id=?1 AND ordinal>=?2 ORDER BY ordinal LIMIT ?3
