Command | INSERT INTO daemon_checkpoints(project_id,source_seq,body) VALUES (?1,?2,?3)
ON CONFLICT(project_id) DO UPDATE SET source_seq=excluded.source_seq,body=excluded.body
WHERE excluded.source_seq > daemon_checkpoints.source_seq
