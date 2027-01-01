Command | UPDATE work_spans
SET last=?3, items=items+1, worked=worked+?4
WHERE thread_id=?1 AND last=?2
