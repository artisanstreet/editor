SELECT item.body, item.id, item.thread_id, item.position, requested.key
FROM json_each(?1) AS requested
JOIN items AS item ON item.id = requested.value
