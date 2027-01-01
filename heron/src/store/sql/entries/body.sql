ItemRow | SELECT body, id, thread_id, position FROM items INDEXED BY items_thread_position WHERE thread_id=?1 AND position=?2
