SELECT id, json_extract(body,'$.title') FROM threads
    WHERE instr(?1, CAST('@' || json_extract(body,'$.title') AS BLOB)) > 0
    ORDER BY json_extract(body,'$.activity_seq') DESC, seq DESC
