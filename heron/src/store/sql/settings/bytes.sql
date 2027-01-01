BytesRow | SELECT COALESCE(SUM(octet_length(value)), 0) AS bytes FROM kv
