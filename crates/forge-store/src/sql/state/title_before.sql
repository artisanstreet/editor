SELECT id, json_extract(body,'$.title') FROM threads
WHERE json_extract(body,'$.title') > '' AND json_extract(body,'$.title') <= ?1
ORDER BY json_extract(body,'$.title') DESC, json_extract(body,'$.activity_seq') DESC, seq DESC
LIMIT 1
