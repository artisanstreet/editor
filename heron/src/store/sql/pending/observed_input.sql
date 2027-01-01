FoundRow | SELECT EXISTS(
    SELECT 1 FROM items WHERE thread_id=?1 AND seq=?2
      AND status='running' AND kind_type='user_message'
) AS is_found
