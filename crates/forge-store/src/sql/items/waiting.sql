WITH waiting AS (
    SELECT thread_id FROM items INDEXED BY items_live_by_thread
    WHERE status IN ('running', 'awaiting_user') AND status = 'awaiting_user'
)
