StateThreadTranscriptRow | SELECT t.body, n.no
FROM threads t
LEFT JOIN thread_numbers n ON n.thread_id = t.id
WHERE t.id = ?1
