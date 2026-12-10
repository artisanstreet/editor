SELECT at / 3600000 AS hour, SUM(weight)
FROM activity
WHERE engine = ?1 AND at >= ?2 AND (?3 IS NULL OR instr(lower(model), lower(?3)) > 0)
GROUP BY hour
