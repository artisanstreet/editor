MaybeValueRow | SELECT cast(MIN(child.value) as text) AS value
FROM json_each(?1) AS child
WHERE child.value = cast(?2 as text)
   OR NOT EXISTS (SELECT 1 FROM content WHERE id = child.value)
