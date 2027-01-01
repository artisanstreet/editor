Command | UPDATE entries SET target=cast(message.target as text)
FROM (SELECT position, json_extract(body,'$.kind.tool.target') AS target FROM items INDEXED BY items_agent_message_target
    WHERE thread_id=?1 AND parent_id IS NULL AND json_extract(body,'$.kind.tool.kind')='agent_message') message
WHERE entries.key IN (?2|message.position, ?3|message.position)
