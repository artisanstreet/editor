ItemRow | SELECT i.body, i.id, i.thread_id, i.position FROM entries e INDEXED BY entries_shape CROSS JOIN items i INDEXED BY items_thread_position
    ON i.thread_id=?3 AND i.position=(e.key & ?4)
WHERE e.key>?1 AND e.key<?2 ORDER BY e.key DESC LIMIT ?5
