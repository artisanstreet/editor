WITH ready_inputs AS NOT MATERIALIZED (
    SELECT pending.thread_id, pending.seq
    FROM items pending INDEXED BY items_pending_inputs
