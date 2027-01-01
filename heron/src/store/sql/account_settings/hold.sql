Command | INSERT INTO account_settings (key, revision, standing) VALUES (?1, ?2, ?3)
ON CONFLICT (key) DO UPDATE SET revision = excluded.revision, standing = excluded.standing
