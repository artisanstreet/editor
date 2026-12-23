SELECT COUNT(*), COALESCE(SUM(kind IN ('tool','agent','plan')), 0), MIN(key), MAX(key)
FROM entries INDEXED BY entries_shape WHERE key>?1 AND key<?2
