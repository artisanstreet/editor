RecallRowidRow | UPDATE items SET seq=?2, body=CASE WHEN json_valid(CAST(body AS TEXT))
    THEN json_set(CAST(body AS TEXT), '$.seq', ?2) ELSE body END
WHERE rowid=(SELECT rowid FROM items WHERE thread_id=?1 ORDER BY seq DESC, rowid DESC LIMIT 1)
    AND NOT EXISTS(SELECT 1 FROM runs WHERE thread_id=?1 AND runs.seq>items.seq)
RETURNING rowid
