CREATE INDEX IF NOT EXISTS threads_updated_parent ON threads(
    COALESCE(json_extract(body, '$.updated_at'), 0),
    json_extract(body, '$.parent_thread_id')
);
