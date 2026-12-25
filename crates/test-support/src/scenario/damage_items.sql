UPDATE items SET body = '{}' WHERE thread_id = ?1;
UPDATE entries SET version = -abs(version) WHERE item_id IN (SELECT id FROM items WHERE thread_id = ?1);
