CREATE TRIGGER entries_projected_elsewhere_insert AFTER INSERT ON entries
  WHEN abs(NEW.version)<>(SELECT version FROM entries_projection) BEGIN
  UPDATE entries_projection SET complete=0;
END;
CREATE TRIGGER entries_projected_elsewhere_update AFTER UPDATE OF version ON entries
  WHEN abs(NEW.version)<>(SELECT version FROM entries_projection) BEGIN
  UPDATE entries_projection SET complete=0;
END;
CREATE INDEX blob_owners_hash ON blob_owners(hash);
CREATE TRIGGER blob_owner_item_delete AFTER DELETE ON items BEGIN
  DELETE FROM blob_owners WHERE owner_kind='item' AND owner_id=OLD.id;
END;
INSERT INTO blob_owners(owner_kind, owner_id, hash)
  SELECT DISTINCT 'draft', d.scope, image.value
  FROM drafts d, json_tree(CASE WHEN json_valid(d.body) THEN d.body END) image WHERE image.type='text' AND image.path GLOB '*.images';
CREATE TRIGGER blob_owner_draft_insert AFTER INSERT ON drafts BEGIN
  INSERT INTO blob_owners(owner_kind, owner_id, hash)
    SELECT DISTINCT 'draft', NEW.scope, image.value FROM json_tree(NEW.body) image
    WHERE image.type='text' AND image.path GLOB '*.images';
END;
CREATE TRIGGER blob_owner_draft_update AFTER UPDATE OF body ON drafts BEGIN
  DELETE FROM blob_owners WHERE owner_kind='draft' AND owner_id=OLD.scope;
  INSERT INTO blob_owners(owner_kind, owner_id, hash)
    SELECT DISTINCT 'draft', NEW.scope, image.value FROM json_tree(NEW.body) image
    WHERE image.type='text' AND image.path GLOB '*.images';
END;
CREATE TRIGGER blob_owner_draft_delete AFTER DELETE ON drafts BEGIN
  DELETE FROM blob_owners WHERE owner_kind='draft' AND owner_id=OLD.scope;
END;
CREATE INDEX runs_thread_seq ON runs(thread_id, seq);
CREATE INDEX runs_session ON runs(thread_id, json_extract(body, '$.session_id'))
  WHERE json_extract(body, '$.session_id') IS NOT NULL;
CREATE INDEX runs_by_thread ON runs(thread_id, id, body);
DROP INDEX items_transcript_rows;
DROP INDEX items_work_spans;
DROP INDEX items_thread_parent_position;
DROP INDEX items_agent_message_target;
CREATE TRIGGER items_position_taken_insert BEFORE INSERT ON items
  WHEN EXISTS(SELECT 1 FROM items WHERE thread_id=NEW.thread_id AND position=NEW.position AND id<>NEW.id) BEGIN
  SELECT RAISE(ABORT, 'another item of the thread has this position');
END;
CREATE TRIGGER items_position_taken_update BEFORE UPDATE OF thread_id, position ON items
  WHEN EXISTS(SELECT 1 FROM items WHERE thread_id=NEW.thread_id AND position=NEW.position AND rowid<>OLD.rowid) BEGIN
  SELECT RAISE(ABORT, 'another item of the thread has this position');
END;
