TranscriptAnsweredContinuationRow | SELECT coalesce((
    SELECT status = 'done' AND json_extract(body, '$.continuation') IS NOT NULL
    FROM runs
    WHERE thread_id = ?1 AND rowid > (SELECT rowid FROM runs WHERE id = ?2)
      AND (status = 'done' OR json_extract(body, '$.continuation') IS NULL)
    ORDER BY rowid
    LIMIT 1
), 0) AS is_answered
