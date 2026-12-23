SELECT body, id, thread_id, position FROM items INDEXED BY items_pending_input WHERE thread_id=?1 AND position<=?2 AND status='running'
AND kind_type='user_message'
