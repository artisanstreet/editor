BodyRow | WITH newest AS (
    SELECT run_id FROM items WHERE thread_id=?1 AND kind_type='assistant_message'
        AND parent_id IS NULL ORDER BY position DESC LIMIT 1
)
SELECT body FROM items WHERE thread_id=?1 AND kind_type='assistant_message'
    AND parent_id IS NULL AND run_id IS (SELECT run_id FROM newest)
    ORDER BY json_extract(body,'$.kind.phase')='final' DESC, position DESC LIMIT 1
