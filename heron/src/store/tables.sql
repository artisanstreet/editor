CREATE TABLE projects (
    id   TEXT PRIMARY KEY NOT NULL,
    seq  INTEGER NOT NULL,
    body TEXT NOT NULL
);

CREATE TABLE threads (
    id   TEXT PRIMARY KEY NOT NULL,
    seq  INTEGER NOT NULL,
    body TEXT NOT NULL
);

CREATE TABLE items (
    id        TEXT PRIMARY KEY NOT NULL,
    thread_id TEXT NOT NULL,
    position  INTEGER NOT NULL,
    seq       INTEGER NOT NULL,
    run_id    TEXT,
    native_id TEXT,
    status    TEXT NOT NULL,
    body      TEXT NOT NULL
, edit_added INTEGER, edit_removed INTEGER, kind_type TEXT, parent_id TEXT, work INTEGER NOT NULL DEFAULT 0, outline TEXT);

CREATE TABLE runs (
    id        TEXT PRIMARY KEY NOT NULL,
    thread_id TEXT NOT NULL,
    seq       INTEGER NOT NULL,
    status    TEXT NOT NULL,
    body      TEXT NOT NULL
, usage_account TEXT);

CREATE TABLE kv (
    key   TEXT PRIMARY KEY NOT NULL,
    seq   INTEGER NOT NULL,
    value TEXT NOT NULL
);

CREATE TABLE drafts (
    scope TEXT PRIMARY KEY NOT NULL,
    body  TEXT NOT NULL
, revision INTEGER NOT NULL DEFAULT 1);

CREATE TABLE authorized_keys (
    id         TEXT PRIMARY KEY NOT NULL,
    name       TEXT NOT NULL,
    public_key TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    last_seen  INTEGER
);

CREATE TABLE pair_codes (
    code_sha256 TEXT PRIMARY KEY NOT NULL,
    expires_at  INTEGER NOT NULL
, redeemed_by TEXT);

CREATE TABLE secrets (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);

CREATE TABLE prompt_versions (
    version  INTEGER PRIMARY KEY,
    text     TEXT NOT NULL,
    saved_at INTEGER NOT NULL
);

CREATE VIEW thread_search_content AS
 SELECT t.rowid AS rowid, COALESCE(json_extract(t.body,'$.title'),'') || ' ' || COALESCE(json_extract(p.body,'$.name'),'') AS content
 FROM threads t LEFT JOIN projects p ON p.id=json_extract(t.body,'$.project_id');

CREATE VIRTUAL TABLE threads_search USING fts5(content,content='thread_search_content',content_rowid='rowid',tokenize='trigram',columnsize=0);

CREATE TABLE thread_edit_totals(thread_id TEXT PRIMARY KEY NOT NULL, added INTEGER NOT NULL, removed INTEGER NOT NULL, operations INTEGER NOT NULL);

CREATE TABLE content(id TEXT PRIMARY KEY NOT NULL, bytes INTEGER NOT NULL, lines INTEGER NOT NULL,
unreferenced_at INTEGER);

CREATE TABLE content_chunks(content_id TEXT NOT NULL,start INTEGER NOT NULL,data BLOB NOT NULL,PRIMARY KEY(content_id,start)) WITHOUT ROWID;

CREATE TABLE item_content(item_id TEXT NOT NULL,content_id TEXT NOT NULL,PRIMARY KEY(item_id,content_id)) WITHOUT ROWID;

CREATE TABLE content_collections(content_id TEXT PRIMARY KEY NOT NULL, count INTEGER NOT NULL, authored_bytes INTEGER NOT NULL, structural_bytes INTEGER NOT NULL);

CREATE TABLE content_records(content_id TEXT NOT NULL, ordinal INTEGER NOT NULL,
  start INTEGER NOT NULL, end INTEGER NOT NULL, record_key TEXT, record_label TEXT, PRIMARY KEY(content_id,ordinal)) WITHOUT ROWID;

CREATE TABLE content_dependencies(parent_id TEXT NOT NULL,child_id TEXT NOT NULL,
  PRIMARY KEY(parent_id,child_id), CHECK(parent_id<>child_id)) WITHOUT ROWID;

CREATE TABLE source_indexes(source_id TEXT NOT NULL, format TEXT NOT NULL CHECK(format IN ('literal','markdown')), version INTEGER NOT NULL,
 metadata_id TEXT NOT NULL, leaf_count INTEGER NOT NULL, PRIMARY KEY(source_id,format,version)) WITHOUT ROWID;

CREATE TABLE source_index_leaves(source_id TEXT NOT NULL, format TEXT NOT NULL CHECK(format IN ('literal','markdown')), version INTEGER NOT NULL, ordinal INTEGER NOT NULL,
 source_start INTEGER NOT NULL, source_end INTEGER NOT NULL, metadata_start INTEGER NOT NULL, metadata_end INTEGER NOT NULL,
 PRIMARY KEY(source_id,format,version,ordinal)) WITHOUT ROWID;

CREATE TABLE continues(thread_id TEXT PRIMARY KEY NOT NULL, seq INTEGER NOT NULL, reason TEXT NOT NULL, due_at INTEGER);

CREATE TABLE removed_threads(id TEXT PRIMARY KEY NOT NULL, seq INTEGER NOT NULL);

CREATE TABLE authorized_keys_revision(revision INTEGER NOT NULL);

CREATE TABLE database_rollbacks(id INTEGER PRIMARY KEY CHECK(id=1), found INTEGER NOT NULL, restored INTEGER NOT NULL,
  set_aside TEXT NOT NULL, at INTEGER NOT NULL);

CREATE TABLE content_diffs(content_id TEXT PRIMARY KEY NOT NULL, added INTEGER NOT NULL, removed INTEGER NOT NULL) WITHOUT ROWID;

CREATE TABLE work_spans(thread_id TEXT NOT NULL, first INTEGER NOT NULL, last INTEGER NOT NULL, run_id TEXT,
  items INTEGER NOT NULL CHECK(items > 0), worked INTEGER NOT NULL CHECK(worked BETWEEN 0 AND items),
  PRIMARY KEY(thread_id, first)) WITHOUT ROWID;

CREATE TABLE outline_revisions(thread_id TEXT PRIMARY KEY NOT NULL, revision INTEGER NOT NULL) WITHOUT ROWID;

CREATE TABLE resource_capture (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    from_position INTEGER NOT NULL
);

CREATE TABLE memories (
    id          INTEGER PRIMARY KEY,
    project_id  TEXT,
    name        TEXT NOT NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('user', 'feedback', 'project', 'reference')),
    description TEXT NOT NULL,
    body        TEXT NOT NULL,
    updated_at  INTEGER NOT NULL
);

CREATE TABLE account_settings_cursor(id INTEGER PRIMARY KEY CHECK(id=1), account_id TEXT NOT NULL, revision INTEGER);

CREATE TABLE account_settings(key TEXT PRIMARY KEY NOT NULL, revision INTEGER NOT NULL, standing TEXT NOT NULL) WITHOUT ROWID;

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

CREATE TABLE daemon_checkpoints (
    project_id TEXT PRIMARY KEY NOT NULL,
    source_seq INTEGER NOT NULL,
    body TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE thread_numbers(no INTEGER PRIMARY KEY, thread_id TEXT NOT NULL UNIQUE);

CREATE TABLE entries(key INTEGER PRIMARY KEY, item_id TEXT, run_id TEXT, parent_id TEXT, position INTEGER NOT NULL,
  target TEXT, seq INTEGER, status TEXT, created_at INTEGER, updated_at INTEGER, kind TEXT, version INTEGER NOT NULL,
  activity TEXT, bytes INTEGER, lines INTEGER, leaves INTEGER, whole INTEGER, entry TEXT,
  CHECK(version<=0 OR (item_id IS NOT NULL AND seq IS NOT NULL AND status IS NOT NULL AND created_at IS NOT NULL
    AND updated_at IS NOT NULL AND kind IS NOT NULL AND bytes IS NOT NULL AND lines IS NOT NULL AND whole IS NOT NULL
    AND entry IS NOT NULL)));

CREATE TABLE entries_projection(id INTEGER PRIMARY KEY CHECK(id=1), version INTEGER NOT NULL, complete INTEGER NOT NULL);

CREATE TABLE blob_owners(owner_kind TEXT NOT NULL, owner_id TEXT NOT NULL, hash TEXT NOT NULL,
  PRIMARY KEY(owner_kind, owner_id, hash)) WITHOUT ROWID;

CREATE TABLE queued_messages(id TEXT PRIMARY KEY NOT NULL, thread_id TEXT NOT NULL, body TEXT NOT NULL);

CREATE TABLE item_text(rowid INTEGER PRIMARY KEY, thread_id TEXT NOT NULL, item_id TEXT NOT NULL,
  kind TEXT NOT NULL, created_at INTEGER NOT NULL, text TEXT NOT NULL, output TEXT NOT NULL, paths TEXT NOT NULL,
  folded TEXT NOT NULL DEFAULT '');

CREATE VIRTUAL TABLE item_search USING fts5(text,paths,content='item_text',content_rowid='rowid',tokenize='trigram');

CREATE VIRTUAL TABLE message_search USING fts5(folded,content='item_text',content_rowid='rowid',tokenize='trigram case_sensitive 1',columnsize=0);

CREATE TABLE recall_index(version INTEGER NOT NULL, building_after INTEGER);

CREATE TABLE item_search_docsize(id INTEGER PRIMARY KEY, sz BLOB NOT NULL);

CREATE TABLE item_search_data(id INTEGER PRIMARY KEY, block BLOB NOT NULL);
