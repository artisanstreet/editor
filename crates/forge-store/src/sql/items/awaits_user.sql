SELECT EXISTS(SELECT 1 FROM items INDEXED BY items_live_by_thread WHERE thread_id=?1 AND status IN ('running','awaiting_user') AND status='awaiting_user')
