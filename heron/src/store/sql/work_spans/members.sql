MembersRow | SELECT COUNT(*) AS items, COALESCE(SUM(kind IN ('tool','agent','plan')), 0) AS worked, MIN(key) AS first, MAX(key) AS last
FROM entries INDEXED BY entries_shape WHERE key>?1 AND key<?2
