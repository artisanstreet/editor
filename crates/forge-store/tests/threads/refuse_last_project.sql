CREATE TRIGGER refuse_last_project BEFORE INSERT ON kv WHEN NEW.key = 'last_project'
BEGIN
    SELECT RAISE(ABORT, 'last project refused');
END;
