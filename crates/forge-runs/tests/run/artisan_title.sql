WITH examples(id, position, kind) AS (
    VALUES ('a', 1, '{"type":"agent","description":"Review","label":"Ada"}'),
           ('z', 2, '{"type":"agent","description":"Build","label":"Zoe"}'),
           ('message', 3, '{"type":"user_message","text":"Hello"}'),
           ('legacy', 4, '{"type":"agent","description":"Test","label":null}'),
           ('broken', 5, '{"type":"agent","label":"Missing description"}')
)
INSERT INTO items(id, thread_id, position, seq, status, kind_type, body)
SELECT id, 'parent', position, position, 'done', json_extract(kind, '$.type'),
       json_object('id', id, 'thread_id', 'parent', 'position', position, 'seq', position,
                   'status', 'done', 'created_at', 0, 'updated_at', 0, 'kind', json(kind))
FROM examples
