NeighbourRow | SELECT key, run_id,
    (SELECT key FROM entries INDEXED BY entries_shape WHERE key>?3 AND key<?4 ORDER BY key DESC LIMIT 1) AS breaker
FROM entries INDEXED BY entries_shape
WHERE key>?1 AND key<?2
ORDER BY key DESC LIMIT 1
