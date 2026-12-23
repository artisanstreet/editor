UPDATE items SET body=json_set(body, '$.position', position+500) WHERE id='b'
