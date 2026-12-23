SELECT t.thread_id,json_extract(h.body,'$.title'),t.item_id,t.kind,t.created_at,
       snippet(item_search,0,'**','**','…',24)
FROM item_search s JOIN item_text t ON t.rowid=s.rowid JOIN threads h ON h.id=t.thread_id
WHERE item_search MATCH ?1 AND s.rowid=?2
