WITH picked AS MATERIALIZED (
    SELECT value AS id, key AS ordinal FROM json_each(?2)
)
SELECT t.thread_id,json_extract(h.body,'$.title'),t.item_id,t.kind,t.created_at,
       snippet(item_search,0,'**','**','…',24)
FROM item_search s
CROSS JOIN picked p ON p.id = +s.rowid
CROSS JOIN item_text t ON t.rowid=s.rowid
CROSS JOIN threads h ON h.id=t.thread_id
WHERE item_search MATCH ?1 AND s.rowid BETWEEN ?3 AND ?4
ORDER BY p.ordinal
