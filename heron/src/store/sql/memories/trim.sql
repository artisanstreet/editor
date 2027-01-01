Command | DELETE FROM memory_revisions WHERE revision IN (
    SELECT revision FROM memory_revisions WHERE project_id IS ?1 AND name = ?2
    ORDER BY revision DESC LIMIT -1 OFFSET 20
)
