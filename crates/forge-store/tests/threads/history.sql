WITH RECURSIVE history(seq) AS (
  SELECT ?2 UNION ALL SELECT seq+1 FROM history WHERE seq<?3
)
INSERT INTO threads(id, seq, body)
SELECT 'thread-'||seq, seq, json_set(?1, '$.id', 'thread-'||seq, '$.seq', seq,
  '$.activity_seq', seq, '$.read_seq', seq-?4)
FROM history
