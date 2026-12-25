SELECT t.rowid,t.thread_id,json_extract(h.body,'$.title'),t.item_id,t.paths,t.created_at
FROM item_search s CROSS JOIN item_text t ON t.rowid=s.rowid CROSS JOIN threads h ON h.id=t.thread_id
WHERE item_search MATCH ?3 AND s.rowid<=?1 AND (?2 IS NULL OR json_extract(h.body,'$.project_id')=?2)
ORDER BY s.rowid DESC
