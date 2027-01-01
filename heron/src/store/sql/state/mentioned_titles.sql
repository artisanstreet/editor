TitleRow | SELECT id, cast(json_extract(body,'$.title') as text) AS title FROM threads
    WHERE instr(cast(?1 as text), CAST('@' || json_extract(body,'$.title') AS BLOB)) > 0
    ORDER BY json_extract(body,'$.activity_seq') DESC, seq DESC
