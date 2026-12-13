SELECT position AS first, position AS last, NULL, NULL, NULL, body
FROM items INDEXED BY items_transcript_rows
WHERE thread_id=?1 AND parent_id IS NULL AND work=0 AND position>?2 AND position<?3
UNION ALL
SELECT first, last, run_id, items, worked, NULL
FROM work_spans INDEXED BY work_spans_last
WHERE thread_id=?1 AND last>?2 AND first<?3
ORDER BY last ASC
