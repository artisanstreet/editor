Command | INSERT INTO scanned (path, offset) VALUES (?1, ?2) ON CONFLICT (path) DO UPDATE SET offset = excluded.offset
