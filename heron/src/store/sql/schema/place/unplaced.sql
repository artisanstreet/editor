UnplacedRow | SELECT i.thread_id, i.id FROM items i JOIN thread_numbers n ON n.thread_id=i.thread_id
WHERE NOT EXISTS(SELECT 1 FROM entries e
    WHERE e.key IN ((n.no<<?1)|i.position, (n.no<<?1)|?2|i.position, (n.no<<?1)|?3|i.position)) LIMIT 1
