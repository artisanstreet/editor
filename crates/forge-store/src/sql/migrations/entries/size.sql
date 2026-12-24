SELECT
    (SELECT COUNT(*) FROM items),
    (SELECT COALESCE(SUM(LENGTH(parent_id)), 0) FROM items INDEXED BY items_thread_parent_position),
    (SELECT COALESCE(SUM(COALESCE(LENGTH(run_id), 0)+COALESCE(LENGTH(kind_type), 0)), 0)
        FROM items INDEXED BY items_work_spans WHERE parent_id IS NULL AND work=1),
    (SELECT COALESCE(SUM(LENGTH(CAST(body AS BLOB))+4*(LENGTH(id)+LENGTH(thread_id))), 0) FROM runs),
    (SELECT COUNT(*) FROM (SELECT CAST(body AS TEXT) AS body FROM items INDEXED BY items_thread_kind_position
            WHERE kind_type='user_message') message,
        json_each(CASE WHEN json_valid(message.body) THEN message.body END, '$.kind.images'))
        +(SELECT COUNT(*) FROM items INDEXED BY items_thread_kind_position WHERE kind_type='image')
