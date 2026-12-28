CREATE TEMP TRIGGER reject_checkpoint
BEFORE INSERT ON scanned WHEN NEW.path = 'refused'
BEGIN
    SELECT RAISE(ABORT, 'checkpoint refused');
END;
