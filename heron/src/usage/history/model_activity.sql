Hour | SELECT at / 3600000 AS hour, sum(weight) AS weight FROM activity WHERE engine = ?1 AND at >= ?2 AND instr(lower(model), lower(?3)) > 0 GROUP BY at / 3600000 ORDER BY at / 3600000
