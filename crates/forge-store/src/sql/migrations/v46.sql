UPDATE threads SET body=json_set(body,'$.prompted_at',COALESCE(
(SELECT MAX(json_extract(i.body,'$.created_at')) FROM items i
 WHERE i.thread_id=threads.id AND i.kind_type='user_message' AND i.id NOT GLOB 'answer-*'
   AND json_extract(i.body,'$.kind.from_agent') IS NULL
   AND json_extract(i.body,'$.kind.sender') IS NULL),
json_extract(body,'$.created_at'),0));
