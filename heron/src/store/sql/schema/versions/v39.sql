UPDATE items
SET status='cancelled', body=json_set(body,'$.status','cancelled')
WHERE status='running' AND kind_type='user_message' AND run_id IS NULL
  AND (id GLOB 'coordination-watch:*'
    OR id GLOB 'coordination-receipt:*'
    OR id IN (SELECT id FROM coordination_records WHERE kind='message'));
DROP TABLE coordination_events;
DROP TABLE coordination_records;
