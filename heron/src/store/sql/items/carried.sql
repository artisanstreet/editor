ItemsCarriedRow | SELECT items.id, items.native_id, items.run_id, items.parent_id, items.status
  FROM items INDEXED BY items_live_by_thread
 WHERE items.thread_id=?1 AND items.status IN ('running','awaiting_user') AND items.native_id IS NOT NULL
   AND EXISTS (SELECT 1 FROM runs WHERE runs.id=items.run_id AND runs.status!='running')
 ORDER BY items.position
