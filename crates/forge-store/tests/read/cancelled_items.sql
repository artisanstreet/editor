WITH stopped(id, position, run_id, kind_type, kind) AS (
    VALUES
    ('later',100003,'stopped','agent','{"type":"agent","description":"review tests"}'),
    ('earlier',100001,'stopped',NULL,'{"type":"tool","tool":{"kind":"shell","command":"cargo watch","background":true}}'),
    ('message',100002,'stopped','assistant_message','{"type":"assistant_message","text":"Working","phase":"unknown"}'),
    ('other',100004,'other','agent','{"type":"agent","description":"another run"}')
)
INSERT INTO items(id,thread_id,position,seq,run_id,status,kind_type,body)
SELECT id,'thread',position,position,run_id,'cancelled',kind_type,
       json_object('id',id,'thread_id','thread','position',position,'seq',position,
                   'run_id',run_id,'status','cancelled','created_at',1,'updated_at',1,'kind',json(kind))
FROM stopped
