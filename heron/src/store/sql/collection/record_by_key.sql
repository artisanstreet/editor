CollectionRecordByKeyRow | SELECT choice.ordinal, choice.record_label AS label,
       EXISTS (
           SELECT 1 FROM content_records AS other
           WHERE other.content_id=choice.content_id AND other.record_label=choice.record_label
             LIMIT 1 OFFSET 1
       ) AS is_shared
FROM content_records AS choice
WHERE choice.content_id=?1 AND choice.record_key=?2
