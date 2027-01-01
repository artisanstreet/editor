FoundRow | SELECT EXISTS(SELECT 1 FROM continues WHERE thread_id=?1) AS is_found
