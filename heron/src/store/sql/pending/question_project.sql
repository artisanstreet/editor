BodyRow | SELECT body FROM projects
WHERE id = ?1 AND EXISTS (
    SELECT 1 FROM items WHERE id = ?2 AND thread_id = ?3 AND status = 'awaiting_user'
)
