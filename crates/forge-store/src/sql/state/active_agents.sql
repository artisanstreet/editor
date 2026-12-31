SELECT value,
       (SELECT count(*) FROM items INDEXED BY items_live_by_thread
        WHERE thread_id = ?2 AND kind_type = 'agent' AND status IN ('running','awaiting_user'))
FROM kv WHERE key = ?1 AND value <> 'null'
