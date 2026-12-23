SELECT t.rowid,t.kind,t.text,
       CASE WHEN t.rowid IN (SELECT rowid FROM item_search WHERE item_search MATCH ?2) THEN t.paths ELSE '' END,
       d.sz
FROM item_search s JOIN item_text t ON t.rowid=s.rowid JOIN item_search_docsize d ON d.id=s.rowid
     JOIN threads h ON h.id=t.thread_id
WHERE item_search MATCH ?1__SCOPE__
