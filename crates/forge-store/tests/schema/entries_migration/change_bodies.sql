UPDATE items SET body='{torn', parent_id='item-2' WHERE id='item-7';
UPDATE items SET body=x'fffe00', parent_id='item-2' WHERE id='item-10';
UPDATE items SET body=CAST(body AS BLOB) WHERE id='item-12';
UPDATE items SET body=json_set(body, '$.status', 'from_a_newer_version') WHERE id='picture';
UPDATE items SET body=CAST(body AS BLOB) WHERE id='pictures';
