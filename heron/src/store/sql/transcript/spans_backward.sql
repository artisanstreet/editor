SpanRow | SELECT first, last, run_id, items, worked FROM work_spans
WHERE thread_id=?1 AND first<?3 AND last>?2
    AND first>=COALESCE((SELECT MAX(first) FROM work_spans WHERE thread_id=?1 AND first<=?2), 0)
ORDER BY first DESC LIMIT ?4
