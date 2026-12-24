SELECT DISTINCT 'item', i.id, image.value FROM items i, json_each(i.body, '$.kind.images') image WHERE i.kind_type='user_message'
UNION SELECT 'item', id, json_extract(body, '$.kind.blob') FROM items WHERE kind_type='image'
UNION SELECT 'draft', d.scope, image.value FROM drafts d, json_tree(d.body) image
    WHERE image.type='text' AND image.path GLOB '*.images'
ORDER BY 1, 2, 3
