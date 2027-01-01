Command | INSERT INTO entries_projection(id, version, complete) VALUES(1, ?1, NOT EXISTS(SELECT 1 FROM entries))
