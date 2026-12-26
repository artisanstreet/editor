CREATE INDEX IF NOT EXISTS threads_unread_activity ON threads(json_extract(body,'$.activity_seq') DESC)
WHERE (COALESCE(json_extract(body,'$.marked_unread'),0)=1
  OR json_extract(body,'$.activity_seq')>COALESCE(json_extract(body,'$.read_seq'),0))=1
  AND (COALESCE(json_extract(body,'$.archived'),0)=0
    AND json_extract(body,'$.parent_thread_id') IS NULL
    AND COALESCE(json_extract(body,'$.settled_seq'),0)<json_extract(body,'$.activity_seq'))=1;
