ThreadRow | WITH ready_inputs AS NOT MATERIALIZED (
    SELECT pending.thread_id, pending.seq
    FROM items pending INDEXED BY items_pending_inputs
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
SELECT thread_id FROM (
    SELECT thread_id, seq FROM runnable_inputs
    UNION ALL
    SELECT thread_id, seq FROM continues WHERE due_at IS NULL OR due_at <= ?3
)
WHERE ?1 IS NULL OR thread_id NOT IN (SELECT value FROM json_each(?1))
GROUP BY thread_id ORDER BY min(seq) LIMIT ?2
