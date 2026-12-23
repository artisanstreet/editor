SELECT t.rowid,instr(lower(t.text),lower(?2))>0 AS whole_query,
       bm25(item_search,1.0,0.5) * CASE WHEN t.kind IN ('user','assistant','agent','plan','question')
           THEN 3.0 ELSE 1.0 END AS score
FROM item_search s JOIN item_text t ON t.rowid=s.rowid
WHERE item_search MATCH ?1
ORDER BY whole_query DESC,score,t.rowid
