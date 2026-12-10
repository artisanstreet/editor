CREATE TABLE memories (
    id          INTEGER PRIMARY KEY,
    project_id  TEXT,
    name        TEXT NOT NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('user', 'feedback', 'project', 'reference')),
    description TEXT NOT NULL,
    body        TEXT NOT NULL,
    updated_at  INTEGER NOT NULL
);
CREATE UNIQUE INDEX memories_global_name ON memories (name) WHERE project_id IS NULL;
CREATE UNIQUE INDEX memories_project_name ON memories (project_id, name) WHERE project_id IS NOT NULL;
