SELECT t.thread_id,json_extract(h.body,'$.title'),t.item_id,t.kind,t.created_at,
       substr(t.text,1,200),t.rowid
FROM item_text t JOIN threads h ON h.id=t.thread_id
WHERE t.rowid<=?3 AND instr(lower(t.text),lower(?1))>0__SCOPE__
ORDER BY t.rowid DESC LIMIT ?2
