SELECT body, id, thread_id, position FROM items WHERE status IN ('running','awaiting_user')
AND kind_type != 'user_message'
ORDER BY position;
