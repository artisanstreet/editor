FoundRow | SELECT NOT EXISTS (
    SELECT 1 FROM json_each(?2) selected
    WHERE NOT EXISTS (
        SELECT 1 FROM content_records
        WHERE content_id=?1 AND record_key=selected.value
    )
) AS is_found
