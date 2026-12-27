, runnable_inputs AS (
    SELECT pending.thread_id, pending.seq FROM ready_inputs pending
    WHERE (
        SELECT CASE WHEN latest.status IN ('failed', 'refused', 'cancelled')
                    THEN pending.seq > json_extract(latest.body, '$.input_cutoff') END
        FROM runs latest WHERE latest.thread_id = pending.thread_id
        ORDER BY latest.rowid DESC LIMIT 1
    ) IS NOT FALSE
)
