PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
CREATE TABLE IF NOT EXISTS readings (
    engine TEXT NOT NULL,
    window_key TEXT NOT NULL,
    at INTEGER NOT NULL,
    used_percent REAL NOT NULL,
    resets_at INTEGER,
    PRIMARY KEY (engine, window_key, at)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS activity (
    engine TEXT NOT NULL,
    id TEXT NOT NULL,
    at INTEGER NOT NULL,
    model TEXT NOT NULL,
    weight REAL NOT NULL,
    PRIMARY KEY (engine, id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS activity_by_time ON activity (engine, at);
CREATE TABLE IF NOT EXISTS scanned (
    path TEXT PRIMARY KEY,
    offset INTEGER NOT NULL
) WITHOUT ROWID;
