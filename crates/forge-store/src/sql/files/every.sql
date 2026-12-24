SELECT t.rowid,t.thread_id,json_extract(h.body,'$.title'),t.item_id,t.paths,t.created_at
FROM item_text t CROSS JOIN threads h ON h.id=t.thread_id
WHERE t.rowid<=?1 AND t.kind='tool' AND t.paths<>'' AND (?2 IS NULL OR json_extract(h.body,'$.project_id')=?2)
ORDER BY t.rowid DESC
