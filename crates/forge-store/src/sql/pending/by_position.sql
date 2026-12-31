WITH ready_inputs AS NOT MATERIALIZED (
    SELECT pending.id, pending.thread_id, pending.position, pending.seq, pending.body
    FROM items pending INDEXED BY items_pending_input
