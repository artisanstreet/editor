ThreadRow | SELECT DISTINCT thread_id FROM (SELECT thread_id FROM items INDEXED BY items_thread_position
    GROUP BY thread_id, position HAVING COUNT(*)>1 OR position NOT BETWEEN 1 AND ?1)
