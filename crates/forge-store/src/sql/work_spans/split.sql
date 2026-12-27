SELECT COUNT(*), COALESCE(SUM(kind IN ('tool','agent','plan')), 0),
       (SELECT MAX(key) FROM entries INDEXED BY entries_shape WHERE key>=?1 AND key<?2),
       (SELECT MIN(key) FROM entries INDEXED BY entries_shape WHERE key>?2 AND key<=?3)
FROM entries INDEXED BY entries_shape
WHERE key BETWEEN ?4 AND ?5
