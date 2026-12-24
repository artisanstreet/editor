DELETE FROM items WHERE id='b';
INSERT INTO entries(key, item_id, position, version) VALUES((1000<<42)|7, 'nowhere', 7, 0);
UPDATE entries SET version=0;
UPDATE entries_projection SET complete=0;
