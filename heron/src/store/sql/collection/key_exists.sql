FoundRow | SELECT EXISTS(SELECT 1 FROM content_records WHERE content_id=?1 AND record_key=?2) AS is_found
