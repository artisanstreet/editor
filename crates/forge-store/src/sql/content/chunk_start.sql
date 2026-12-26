SELECT start FROM content_chunks WHERE content_id=CAST(?1 AS TEXT) AND start<=CAST(?2 AS INTEGER) ORDER BY start DESC LIMIT 1
