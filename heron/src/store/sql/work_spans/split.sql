SplitRow | SELECT COUNT(*) AS items, COALESCE(SUM(kind IN ('tool','agent','plan')), 0) AS worked,
       (SELECT MAX(key) FROM entries INDEXED BY entries_shape WHERE key>=?1 AND key<?2) AS left_end,
       (SELECT MIN(key) FROM entries INDEXED BY entries_shape WHERE key>?2 AND key<=?3) AS right_start
FROM entries INDEXED BY entries_shape
WHERE key BETWEEN ?4 AND ?5
