DELETE FROM item_content
WHERE item_id=?1 AND content_id IN (SELECT value FROM json_each(?2))
