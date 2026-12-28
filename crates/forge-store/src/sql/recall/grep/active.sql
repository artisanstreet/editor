SELECT t.rowid,t.thread_id,json_extract(h.body,'$.title'),t.item_id,t.kind,t.text,__OUTPUT__,t.created_at
FROM (
    SELECT t.rowid AS item_row FROM item_text t JOIN threads h ON h.id=t.thread_id
    WHERE t.rowid<=?1__SCOPE__ ORDER BY t.rowid DESC LIMIT __LIMIT__
) page
CROSS JOIN item_text t ON t.rowid=page.item_row
CROSS JOIN threads h ON h.id=t.thread_id
ORDER BY page.item_row DESC
