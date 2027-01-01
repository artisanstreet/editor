StateChangesSinceRow | SELECT seq, 'project' AS kind, CASE WHEN octet_length(body) <= ?5 THEN body END AS body,
       id, NULL AS thread_id, NULL AS position
FROM projects WHERE seq > ?1
UNION ALL SELECT seq, 'thread', CASE WHEN octet_length(body) <= ?5 THEN body END, id, NULL, NULL
FROM threads WHERE seq > ?1
UNION ALL SELECT seq, 'thread_removed', json_quote(id), id, NULL, NULL
FROM removed_threads WHERE seq > ?1
UNION ALL SELECT seq,
    CASE WHEN NOT ?3 OR thread_id = ?4 THEN 'item'
        WHEN status = 'running' THEN 'running_item_state'
        ELSE 'item_state' END,
    CASE WHEN NOT ?3 OR thread_id = ?4 OR status = 'running' THEN
        CASE WHEN octet_length(body) <= ?5 THEN body END
        ELSE json_quote(status) END,
    id, thread_id, position FROM items WHERE seq > ?1
UNION ALL SELECT seq, 'run', CASE WHEN octet_length(body) <= ?5 THEN body END, id, NULL, NULL
FROM runs WHERE seq > ?1
UNION ALL SELECT seq, 'setting', CASE WHEN octet_length(value) <= ?5 THEN value END, key, NULL, NULL
FROM kv WHERE seq > ?1
ORDER BY seq LIMIT ?2
