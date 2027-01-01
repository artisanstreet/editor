BodyRow | SELECT body FROM projects WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM items WHERE id = ?2)
