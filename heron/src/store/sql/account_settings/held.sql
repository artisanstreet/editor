HeldRow | SELECT NULL AS key, revision, NULL AS standing
FROM account_settings_cursor
WHERE id = 1 AND account_id = ?1
UNION ALL
SELECT held.key, held.revision, held.standing
FROM account_settings_cursor AS cursor
CROSS JOIN account_settings AS held
WHERE cursor.id = 1 AND cursor.account_id = ?1
