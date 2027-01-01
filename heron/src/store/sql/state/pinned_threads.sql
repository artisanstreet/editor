BodyRow | WITH page(id) AS (SELECT value FROM json_each(?1)), pinned AS (
  SELECT rowid AS thread_row, json_extract(body,'$.activity_seq') AS activity
  FROM threads
  WHERE (COALESCE(json_extract(body,'$.marked_unread'),0)=1
    OR json_extract(body,'$.activity_seq')>COALESCE(json_extract(body,'$.read_seq'),0))=1
    AND (COALESCE(json_extract(body,'$.archived'),0)=0
      AND json_extract(body,'$.parent_thread_id') IS NULL
      AND COALESCE(json_extract(body,'$.settled_seq'),0)<json_extract(body,'$.activity_seq'))=1
    AND id NOT IN page
  UNION
  SELECT rowid, json_extract(body,'$.activity_seq')
  FROM threads
  WHERE id IN (
    SELECT thread_id FROM runs WHERE status='running'
    UNION ALL SELECT thread_id FROM items INDEXED BY items_awaiting_position WHERE status='awaiting_user')
    AND id NOT IN page
  ORDER BY activity DESC, thread_row LIMIT ?2
)
SELECT body FROM pinned JOIN threads ON threads.rowid=pinned.thread_row
ORDER BY activity DESC, thread_row
