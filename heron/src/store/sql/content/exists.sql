FoundRow | SELECT EXISTS(SELECT 1 FROM content WHERE id=?1) AS is_found
