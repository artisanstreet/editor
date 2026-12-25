CREATE TABLE items(id TEXT PRIMARY KEY, body TEXT NOT NULL);
WITH RECURSIVE images(image) AS (SELECT 1 UNION ALL SELECT image + 1 FROM images WHERE image < 5000)
INSERT INTO items(rowid, id, body)
SELECT image * 7, image, json_object('kind', json_object('images', json_array(printf('%064x', image)))) FROM images;
INSERT INTO items(id, body) VALUES ('broken', 'not json'), ('short', '{"blob":"feed"}');
CREATE TABLE checkpoints(id TEXT PRIMARY KEY, body TEXT NOT NULL) WITHOUT ROWID;
INSERT INTO checkpoints VALUES ('one', json_object('blob', printf('%064x', 65261)));
