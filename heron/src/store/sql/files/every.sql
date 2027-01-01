TouchedRow | SELECT t.rowid,t.thread_id,cast(json_extract(h.body,'$.title') as text) AS title,t.item_id,t.paths,t.created_at
FROM item_text t CROSS JOIN threads h ON h.id=t.thread_id
WHERE t.rowid<=?1 AND t.kind='tool' AND t.paths<>'' AND (cast(?2 as text) IS NULL OR json_extract(h.body,'$.project_id')=?2)
ORDER BY t.rowid DESC LIMIT ?3
