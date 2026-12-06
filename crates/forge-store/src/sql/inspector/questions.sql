SELECT json_object('id',id,'questions',json(json_extract(body,'$.kind.questions'))) FROM items INDEXED BY items_live_by_thread
    WHERE thread_id=?1 AND status IN ('running','awaiting_user') AND status='awaiting_user' AND kind_type='question'
    AND json_extract(body,'$.kind.answers') IS NULL ORDER BY position ASC
