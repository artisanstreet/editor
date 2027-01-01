SpanRow | SELECT first, last, run_id, items, worked FROM work_spans INDEXED BY work_spans_last
WHERE thread_id=?1 AND last>?2 AND first<?3
    AND last<=COALESCE((SELECT MIN(last) FROM work_spans WHERE thread_id=?1 AND last>=?3), 9223372036854775807)
ORDER BY last ASC LIMIT ?4
