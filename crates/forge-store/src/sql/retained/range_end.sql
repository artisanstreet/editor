SELECT max(id) FROM (SELECT rowid AS id FROM "__TABLE__" WHERE rowid > ?1 ORDER BY rowid LIMIT ?2)
