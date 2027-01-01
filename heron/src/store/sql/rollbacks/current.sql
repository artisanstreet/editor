RollbacksCurrentRow | WITH notice AS (
    SELECT found,restored,set_aside,at FROM database_rollbacks WHERE id=1
), checkpoint(seq) AS (
SELECT coalesce(max(seq), 0) FROM (
SELECT max(seq) AS seq FROM projects UNION ALL
SELECT max(seq) FROM threads UNION ALL
SELECT max(seq) FROM items UNION ALL
SELECT max(seq) FROM runs UNION ALL
SELECT max(seq) FROM removed_threads UNION ALL
SELECT max(seq) FROM kv)
)
SELECT checkpoint.seq,notice.found,notice.restored,notice.set_aside,notice.at
FROM checkpoint LEFT JOIN notice ON 1
