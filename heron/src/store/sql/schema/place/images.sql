Command | INSERT OR IGNORE INTO blob_owners(owner_kind, owner_id, hash)
SELECT 'item', message.id, coalesce(cast(image.value as text), '')
FROM (SELECT id, CAST(body AS TEXT) AS body FROM items INDEXED BY items_thread_kind_position
    WHERE thread_id=?1 AND kind_type='user_message') message,
    json_each(CASE WHEN json_valid(message.body) THEN message.body END, '$.kind.images') image
WHERE image.type='text'
UNION ALL
SELECT 'item', id, coalesce(cast(json_extract(CAST(body AS TEXT), '$.kind.blob') as text), '') FROM items INDEXED BY items_thread_kind_position
WHERE thread_id=?1 AND kind_type='image' AND json_valid(CAST(body AS TEXT))
    AND json_extract(CAST(body AS TEXT), '$.kind.blob') IS NOT NULL
