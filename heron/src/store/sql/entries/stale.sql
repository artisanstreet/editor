EntriesStaleRow | SELECT cast(e.key as integer) AS key, n.thread_id, i.id, i.run_id, cast(i.body as text) AS body, e.item_id FROM entries e INDEXED BY entries_shape
    LEFT JOIN thread_numbers n ON n.no=(e.key>>?4)
    LEFT JOIN items i INDEXED BY items_thread_position ON i.thread_id=n.thread_id AND i.position=(e.key&?5)
WHERE e.key>?1 AND e.version<>?2 AND e.version<>-?2 ORDER BY e.key LIMIT ?3
