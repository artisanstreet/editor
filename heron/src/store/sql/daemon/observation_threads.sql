IdBodyRow | SELECT id, body FROM threads WHERE id IN (SELECT value FROM json_each(?1))
