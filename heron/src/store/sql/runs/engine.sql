RunsEngineRow | SELECT cast(json_extract(body, '$.engine') as text) AS engine FROM runs WHERE id=?1
