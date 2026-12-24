CREATE TABLE threads(id TEXT PRIMARY KEY, body TEXT NOT NULL);
INSERT INTO threads VALUES('t','{}');
CREATE TABLE item_text(rowid INTEGER PRIMARY KEY, thread_id TEXT NOT NULL, kind TEXT NOT NULL, text TEXT NOT NULL, paths TEXT NOT NULL);
CREATE VIRTUAL TABLE item_search USING fts5(text,paths,content='item_text',content_rowid='rowid',tokenize='trigram');
