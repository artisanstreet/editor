SELECT seq, kind, CASE WHEN length(CAST(body AS BLOB)) <= 16777216 THEN body END, id, thread_id, position FROM (
SELECT seq, 'project' AS kind, body, id, NULL AS thread_id, NULL AS position FROM projects WHERE seq > ?1
UNION ALL SELECT seq, 'thread', body, id, NULL, NULL FROM threads WHERE seq > ?1
UNION ALL SELECT seq, 'thread_removed', json_quote(id), id, NULL, NULL FROM removed_threads WHERE seq > ?1
UNION ALL SELECT seq,
    CASE WHEN NOT ?3 OR thread_id = ?4 THEN 'item'
        WHEN status = 'running' THEN 'running_item_state'
        ELSE 'item_state' END,
    CASE WHEN NOT ?3 OR thread_id = ?4 OR status = 'running' THEN body
        ELSE json_quote(status) END,
    id, thread_id, position FROM items WHERE seq > ?1
UNION ALL SELECT seq, 'run', body, id, NULL, NULL FROM runs WHERE seq > ?1
UNION ALL SELECT seq, 'setting', value, key, NULL, NULL FROM kv WHERE seq > ?1)
ORDER BY 1 LIMIT ?2
