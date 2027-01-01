MaybeNumberRow | SELECT max(id) AS number FROM (SELECT id FROM scanned_bodies WHERE id > ?1 ORDER BY id LIMIT ?2)
