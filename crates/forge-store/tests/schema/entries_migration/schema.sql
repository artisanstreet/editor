SELECT name || ' ' || coalesce(sql, '') FROM sqlite_schema ORDER BY name
