Row | SELECT at, used_percent, resets_at FROM readings WHERE engine = ?1 AND window_key = ?2 AND at >= ?3 ORDER BY at
