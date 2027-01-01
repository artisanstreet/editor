RecallItemsRow | SELECT rowid,body,id FROM items
WHERE rowid>?1 AND status='done' AND json_extract(body,'$.kind.tool.kind')='edit' ORDER BY rowid LIMIT 128
