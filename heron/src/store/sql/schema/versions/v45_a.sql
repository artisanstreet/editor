CREATE TABLE thread_numbers(no INTEGER PRIMARY KEY, thread_id TEXT NOT NULL UNIQUE);
INSERT INTO thread_numbers(thread_id) SELECT id FROM threads UNION SELECT thread_id FROM items ORDER BY 1;
CREATE TABLE entries(key INTEGER PRIMARY KEY, item_id TEXT, run_id TEXT, parent_id TEXT, position INTEGER NOT NULL,
  target TEXT, seq INTEGER, status TEXT, created_at INTEGER, updated_at INTEGER, kind TEXT, version INTEGER NOT NULL,
  activity TEXT, bytes INTEGER, lines INTEGER, leaves INTEGER, whole INTEGER, entry TEXT,
  CHECK(version<=0 OR (item_id IS NOT NULL AND seq IS NOT NULL AND status IS NOT NULL AND created_at IS NOT NULL
    AND updated_at IS NOT NULL AND kind IS NOT NULL AND bytes IS NOT NULL AND lines IS NOT NULL AND whole IS NOT NULL
    AND entry IS NOT NULL)));
CREATE INDEX entries_shape ON entries(key, activity, status, kind, item_id, run_id, version, bytes, lines, leaves);
CREATE INDEX entries_children ON entries(parent_id, key) WHERE parent_id IS NOT NULL;
CREATE INDEX entries_messages ON entries(target, position) WHERE target IS NOT NULL AND parent_id IS NULL;
CREATE INDEX entries_notices ON entries(key, version, activity) WHERE kind='notice' AND parent_id IS NULL;
CREATE TABLE entries_projection(id INTEGER PRIMARY KEY CHECK(id=1), version INTEGER NOT NULL, complete INTEGER NOT NULL);
CREATE TABLE blob_owners(owner_kind TEXT NOT NULL, owner_id TEXT NOT NULL, hash TEXT NOT NULL,
  PRIMARY KEY(owner_kind, owner_id, hash)) WITHOUT ROWID;
