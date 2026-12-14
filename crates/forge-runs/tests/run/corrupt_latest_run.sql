INSERT INTO runs (id, thread_id, seq, status, body)
SELECT 'corrupt-run', id, 0, 'done', '"not a run"' FROM threads
