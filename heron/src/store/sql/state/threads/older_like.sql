BodyRow | SELECT t.body FROM threads t JOIN projects p ON p.id=json_extract(t.body,'$.project_id')
WHERE COALESCE(json_extract(t.body,'$.archived'),0)=cast(?1 as integer)
 AND json_extract(t.body,'$.parent_thread_id') IS NULL
 AND COALESCE(json_extract(p.body,'$.removed'),0)=0
 AND (json_extract(t.body,'$.activity_seq'),t.id)<(cast(?2 as integer),?3)
AND (?4='' OR (COALESCE(json_extract(t.body,'$.title'),'') || ' ' || json_extract(p.body,'$.name')) LIKE '%' || ?4 || '%' ESCAPE '\')
ORDER BY json_extract(t.body,'$.activity_seq') DESC,t.id DESC LIMIT ?5
