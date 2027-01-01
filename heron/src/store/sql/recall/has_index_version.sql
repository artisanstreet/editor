FoundRow | SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='recall_index') AS is_found
