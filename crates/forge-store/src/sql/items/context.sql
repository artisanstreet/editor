SELECT i.body, i.id, i.thread_id, i.position, t.body, n.no
FROM (SELECT ?1 AS id) target
LEFT JOIN items i ON i.id = target.id AND (?2 IS NULL OR i.thread_id = ?2)
LEFT JOIN threads t ON t.id = coalesce(?2, i.thread_id)
LEFT JOIN thread_numbers n ON n.thread_id = t.id
