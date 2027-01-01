MaybeBodyRow | SELECT cast(CASE kind_type
    WHEN 'question' THEN json_object('Question', json_object(
        'id', id,
        'questions', json(json_extract(body, '$.kind.questions'))))
    ELSE CASE json_extract(body, '$.kind.tool.kind')
        WHEN 'shell' THEN json_object('Terminal', json_object(
            'id', id,
            'command', json_extract(body, '$.kind.tool.command'),
            'cwd', json_extract(body, '$.kind.tool.cwd'),
            'status', status,
            'background', json(CASE WHEN COALESCE(json_extract(body, '$.kind.tool.background'), 0)
                OR (SELECT r.status FROM runs r WHERE r.id=items.run_id)!='running'
                THEN 'true' ELSE 'false' END),
            'watch', json(CASE WHEN COALESCE(json_extract(body, '$.kind.tool.watch'), 0)
                THEN 'true' ELSE 'false' END)))
        WHEN 'workflow' THEN json_object('Workflow', json_object(
            'id', id,
            'status', status,
            'name', json_extract(body, '$.kind.tool.name'),
            'progress', json(json_extract(body, '$.kind.tool.progress'))))
    END
END as text) AS body
FROM items INDEXED BY items_live_by_thread
WHERE thread_id=?1 AND status IN ('running','awaiting_user') AND (
    ((kind_type='tool' OR kind_type IS NULL) AND json_extract(body, '$.kind.tool.kind') IN ('shell','workflow'))
    OR (kind_type='question' AND status='awaiting_user' AND json_extract(body, '$.kind.answers') IS NULL)
)
ORDER BY position DESC
