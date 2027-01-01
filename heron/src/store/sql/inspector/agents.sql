BodyRow | SELECT json_object('id',id,'label',COALESCE(json_extract(body,'$.kind.label'),''),
            'description',json_extract(body,'$.kind.description'),'status',status,
            'engine',COALESCE(json_extract(body,'$.kind.engine'),
                (SELECT json_extract(t.body,'$.config.engine') FROM threads t WHERE t.id=?1)),
            'model',json_extract(body,'$.kind.model'),'thread',json_extract(body,'$.kind.thread'),
            'machine',json(json_extract(body,'$.kind.machine')),
            'config',json(COALESCE(
                (SELECT json_extract(t.body,'$.config') FROM threads t WHERE t.id=json_extract(items.body,'$.kind.thread')),
                CASE WHEN json_extract(items.body,'$.kind.thread') IS NULL THEN
                    (SELECT json_extract(t.body,'$.config') FROM threads t WHERE t.id=?1)
                END)),
            'background',json(CASE WHEN COALESCE(json_extract(body,'$.kind.background'),0)
                OR (SELECT r.status FROM runs r WHERE r.id=items.run_id)!='running'
                THEN 'true' ELSE 'false' END)) AS body FROM items INDEXED BY items_live_by_thread
         WHERE thread_id=?1 AND kind_type='agent'
            AND status IN ('running','awaiting_user')
            AND NOT EXISTS (
                SELECT 1 FROM runs r INDEXED BY runs_session WHERE r.thread_id=?1
                    AND json_extract(r.body, '$.session_id') IS NOT NULL
                    AND json_extract(r.body, '$.session_id')=COALESCE(json_extract(items.body,'$.kind.agent_id'),'')
            ) ORDER BY position DESC
