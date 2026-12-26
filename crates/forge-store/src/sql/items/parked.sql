SELECT items.body, items.id, items.thread_id, items.position, items.native_id
  FROM items INDEXED BY items_live_by_thread
 WHERE items.thread_id=?1 AND items.status IN ('running','awaiting_user')
   AND items.native_id IN (SELECT value FROM json_each(?2))
 ORDER BY items.position
