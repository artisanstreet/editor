TouchedRow | SELECT t.rowid,t.thread_id,cast(json_extract(h.body,'$.title') as text) AS title,t.item_id,t.paths,t.created_at
FROM item_search s CROSS JOIN item_text t ON t.rowid=s.rowid CROSS JOIN threads h ON h.id=t.thread_id
WHERE item_search MATCH ?1 AND s.rowid<=?2
  AND (?4 IS NULL OR t.thread_id=?4)
  AND (cast(?5 as text) IS NULL OR json_extract(h.body,'$.project_id')=?5)
  AND (cast(?6 as text) IS NULL OR COALESCE((SELECT json_extract(r.body,'$.engine') FROM items i JOIN runs r ON r.id=i.run_id WHERE i.rowid=t.rowid),json_extract(h.body,'$.config.engine'))=?6)
  AND (?7 IS NULL OR t.created_at>=?7)
  AND (?8 IS NULL OR t.created_at<?8)
  AND (?9='[]' OR t.kind IN (SELECT value FROM json_each(?9)))
  AND (NOT ?10 OR COALESCE(json_extract(h.body,'$.archived'),0)=0)
ORDER BY s.rowid DESC LIMIT ?3
