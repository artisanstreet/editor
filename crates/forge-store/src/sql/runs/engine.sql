SELECT json_extract(body, '$.engine') FROM runs WHERE id=?1
