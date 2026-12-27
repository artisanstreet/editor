BEGIN;
UPDATE account_settings_cursor SET account_id = 'bob', revision = 2 WHERE id = 1;
INSERT INTO account_settings (key, revision, standing) VALUES ('bob-key', 2, '{"type":"removed"}');
COMMIT;
