Command | UPDATE entries SET kind='notice'
FROM (SELECT position FROM items INDEXED BY items_thread_kind_position WHERE thread_id=?1 AND kind_type='notice') notice
WHERE entries.key IN (?2|notice.position, ?3|notice.position)
