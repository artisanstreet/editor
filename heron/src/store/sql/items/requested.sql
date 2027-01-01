ItemsRequestedRow | SELECT item.body, item.id, item.thread_id, item.position, cast(requested.key as integer) AS key
FROM json_each(?1) AS requested
JOIN items AS item ON item.id = requested.value
