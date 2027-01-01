CREATE INDEX IF NOT EXISTS threads_settled ON threads(id)
WHERE (COALESCE(json_extract(body,'$.archived'),0)=0
  AND json_extract(body,'$.parent_thread_id') IS NULL
  AND COALESCE(json_extract(body,'$.settled_seq'),0)>0
  AND json_extract(body,'$.settled_seq')>=json_extract(body,'$.activity_seq'))=1;
