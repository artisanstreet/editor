FoundRow | SELECT EXISTS (
    SELECT 1
    FROM threads
    WHERE id = ?1
      AND json_extract(body, '$.parent_thread_id') IS NULL
      AND NOT EXISTS (SELECT 1 FROM items WHERE id = ?2)
) AS is_found
