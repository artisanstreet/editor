Command | UPDATE items SET position=?2, body=CASE WHEN json_valid(CAST(body AS TEXT))
    THEN json_set(CAST(body AS TEXT), '$.position', ?2) ELSE body END
WHERE rowid=?1
