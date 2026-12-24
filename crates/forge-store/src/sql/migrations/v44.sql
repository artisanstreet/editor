CREATE TABLE memory_revisions (
    revision INTEGER PRIMARY KEY,
    project_id TEXT,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    description TEXT NOT NULL,
    body TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    origin TEXT NOT NULL
);
CREATE INDEX memory_history ON memory_revisions(project_id,name,revision DESC);
INSERT INTO memory_revisions(project_id, name, kind, description, body, updated_at, origin)
SELECT project_id, name, kind, description, body, updated_at, '{"kind":"existing"}' FROM memories;
CREATE TABLE daemon_checkpoints (
    project_id TEXT PRIMARY KEY,
    source_seq INTEGER NOT NULL,
    body TEXT NOT NULL
) WITHOUT ROWID;
