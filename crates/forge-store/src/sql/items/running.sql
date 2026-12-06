SELECT body FROM items INDEXED BY items_live WHERE status IN ('running','awaiting_user') AND status='running' LIMIT ?1
