SELECT body, id, thread_id, position,
       EXISTS(SELECT 1 FROM waiting WHERE thread_id = ?2)
FROM items WHERE id = ?1
