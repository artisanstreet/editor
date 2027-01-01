MaybeValueRow | SELECT cast(image.value as text) AS value
FROM (SELECT DISTINCT owner_id FROM blob_owners WHERE owner_kind='item') owner
CROSS JOIN items i ON i.id=owner.owner_id
CROSS JOIN json_each(i.body, CASE i.kind_type WHEN 'image' THEN '$.kind.blob' ELSE '$.kind.images' END) image
WHERE i.kind_type IN ('user_message','image') AND image.type='text'
UNION ALL
SELECT cast(image.value as text) AS value
FROM (SELECT DISTINCT owner_id FROM blob_owners WHERE owner_kind='draft') owner
CROSS JOIN drafts d ON d.scope=owner.owner_id
CROSS JOIN json_tree(d.body) image
WHERE image.type='text' AND image.path GLOB '*.images'
