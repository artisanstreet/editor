ItemRow | SELECT body, id, thread_id, position FROM items WHERE thread_id=?1 AND kind_type='agent'
    AND json_extract(body,'$.kind.machine') IS NOT NULL ORDER BY position
