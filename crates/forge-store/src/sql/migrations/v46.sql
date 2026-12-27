CREATE TABLE queued_messages(no INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE, thread_id TEXT NOT NULL, body TEXT NOT NULL);
CREATE INDEX queued_messages_by_thread ON queued_messages(thread_id, no);
CREATE TRIGGER blob_owner_queued_insert AFTER INSERT ON queued_messages BEGIN
  INSERT OR IGNORE INTO blob_owners(owner_kind, owner_id, hash)
    SELECT 'queued', NEW.id, image.value FROM json_each(NEW.body, '$.images') image;
END;
CREATE TRIGGER blob_owner_queued_delete AFTER DELETE ON queued_messages BEGIN
  DELETE FROM blob_owners WHERE owner_kind='queued' AND owner_id=OLD.id;
END;
