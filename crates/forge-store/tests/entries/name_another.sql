UPDATE items SET body=json_set(body, '$.id', 'c', '$.thread_id', 'second', '$.position', position+500) WHERE id='b'
