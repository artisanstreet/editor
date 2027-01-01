ItemsAgentPageRow | SELECT i.body, i.id, i.thread_id, i.position, n.no
FROM items i
LEFT JOIN thread_numbers n ON n.thread_id = i.thread_id
WHERE i.id = ?1
