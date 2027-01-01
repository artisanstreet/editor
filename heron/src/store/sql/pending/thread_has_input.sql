FoundRow | WITH ready_inputs AS NOT MATERIALIZED (
    SELECT pending.id, pending.thread_id, pending.position, pending.seq, pending.body
    FROM items pending INDEXED BY items_pending_input
    WHERE pending.status = 'running' AND pending.kind_type = 'user_message'
      AND (pending.thread_id NOT GLOB 'daemon-*' OR pending.id GLOB 'ask-*' OR NOT EXISTS (
        SELECT 1 FROM items source
        JOIN items sibling INDEXED BY items_live_by_thread
          ON sibling.run_id = source.run_id AND sibling.thread_id = source.thread_id
        WHERE source.id = json_extract(pending.body, '$.kind.from_agent')
          AND source.thread_id = pending.thread_id AND source.kind_type = 'agent'
          AND sibling.kind_type = 'agent' AND sibling.status IN ('running', 'awaiting_user')
          AND json_extract(sibling.body, '$.kind.background') = 1
          AND json_extract(sibling.body, '$.kind.thread') IS NOT NULL
      ))
)
, runnable_inputs AS (
    SELECT pending.thread_id, pending.seq FROM ready_inputs pending
    WHERE (
        SELECT CASE WHEN latest.status IN ('failed', 'refused', 'cancelled')
                    THEN pending.seq > json_extract(latest.body, '$.input_cutoff') END
        FROM runs latest WHERE latest.thread_id = pending.thread_id
        ORDER BY latest.rowid DESC LIMIT 1
    ) IS NOT FALSE
)
SELECT EXISTS(SELECT 1 FROM runnable_inputs WHERE thread_id = ?1) AS is_found
