SELECT DISTINCT j.value FROM "__TABLE__" t, json_tree(t.body) j
WHERE t.rowid > ?1 AND t.rowid <= ?2
  AND json_valid(t.body) AND j.type = 'text' AND length(j.value) = 64
