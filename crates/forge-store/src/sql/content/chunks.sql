SELECT start,data FROM content_chunks WHERE content_id=CAST(?1 AS TEXT) AND start>=CAST(?2 AS INTEGER) AND start<CAST(?3 AS INTEGER) ORDER BY start
