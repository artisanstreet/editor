ResourcesViewProjectRow | SELECT EXISTS (
    SELECT 1 FROM items, resource_capture
    WHERE items.id = ?1 AND items.thread_id = ?2 AND items.position <= resource_capture.from_position
) AS is_found, (SELECT body FROM projects WHERE id = ?3) AS project
