CREATE INDEX IF NOT EXISTS threads_parent_agent ON threads(json_extract(body, '$.parent_thread_id'), seq)
    WHERE json_extract(body, '$.spawned_by') IS NOT NULL;
