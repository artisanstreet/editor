MaybeValueRow | SELECT DISTINCT cast(j.value as text) AS value FROM scanned_bodies t, json_tree(t.body) j
WHERE t.id > ?1 AND t.id <= ?2
  AND json_valid(t.body) AND j.type = 'text' AND length(j.value) = 64
