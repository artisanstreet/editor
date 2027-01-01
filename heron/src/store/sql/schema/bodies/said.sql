RecallItemsRow | SELECT rowid,body,id FROM items WHERE rowid>?1 AND kind_type='user_message' ORDER BY rowid LIMIT 128
