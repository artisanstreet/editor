SELECT body
FROM items
WHERE seq > ?1 AND seq <= ?2
  AND ((kind_type = 'assistant_message' AND thread_id LIKE 'daemon-%' AND status = 'done' AND json_extract(body,'$.kind.phase') = 'final' AND id NOT LIKE 'ack-%')
       OR (kind_type = 'tool' AND status IN ('done', 'failed') AND json_extract(body,'$.kind.tool.kind') = 'shell'))
ORDER BY seq
LIMIT 64
