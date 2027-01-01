Command | INSERT INTO account_settings_cursor (id, account_id, revision) VALUES (1, ?1, ?2)
ON CONFLICT (id) DO UPDATE SET account_id = excluded.account_id, revision = excluded.revision
