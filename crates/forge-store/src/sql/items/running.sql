SELECT body, id, thread_id, position FROM items INDEXED BY items_live WHERE status IN ('running','awaiting_user') AND status='running' AND json_extract(body, '$.parent_id') IS NULL
