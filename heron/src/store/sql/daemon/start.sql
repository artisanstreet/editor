DaemonStartRow | SELECT enabled.seq, cast(profile.value as text) AS profile
FROM kv enabled LEFT JOIN kv profile ON profile.key = ?2
WHERE enabled.key = ?1 AND enabled.value = 'true' AND enabled.seq != 0
  AND (?3 IS NULL OR enabled.seq = ?3)
