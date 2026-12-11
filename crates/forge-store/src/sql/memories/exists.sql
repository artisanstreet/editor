SELECT EXISTS (SELECT 1 FROM memories WHERE project_id IS ?1 AND name = ?2)
