SELECT t.thread_id,json_extract(h.body,'$.title'),t.item_id,t.paths,t.created_at
FROM item_search s JOIN item_text t ON t.rowid=s.rowid JOIN threads h ON h.id=t.thread_id
WHERE item_search MATCH ?1__SCOPE__
ORDER BY s.rowid DESC
