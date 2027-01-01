PlacedHitRow | SELECT t.thread_id,cast(json_extract(h.body,'$.title') as text) AS title,t.item_id,t.kind,t.created_at,
       substr(t.output,max(1,instr(lower(t.output),lower(?4))-80),240) AS snippet,t.rowid
FROM item_text t CROSS JOIN threads h ON h.id=t.thread_id
WHERE t.rowid<=?3 AND instr(lower(t.output),lower(?4))>0 AND NOT (t.rowid IN (SELECT rowid FROM item_search WHERE item_search MATCH ?1))
  AND (?5 IS NULL OR t.thread_id=?5)
  AND (cast(?6 as text) IS NULL OR json_extract(h.body,'$.project_id')=?6)
  AND (cast(?7 as text) IS NULL OR COALESCE((SELECT json_extract(r.body,'$.engine') FROM items i JOIN runs r ON r.id=i.run_id WHERE i.rowid=t.rowid),json_extract(h.body,'$.config.engine'))=?7)
  AND (?8 IS NULL OR t.created_at>=?8)
  AND (?9 IS NULL OR t.created_at<?9)
  AND (?10='[]' OR t.kind IN (SELECT value FROM json_each(?10)))
  AND (NOT ?11 OR COALESCE(json_extract(h.body,'$.archived'),0)=0)
ORDER BY t.rowid DESC LIMIT ?2
