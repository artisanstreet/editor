FoundRow | SELECT EXISTS(SELECT 1 FROM projects WHERE seq > ?1) AS is_found
