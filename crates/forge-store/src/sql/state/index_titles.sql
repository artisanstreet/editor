CREATE INDEX IF NOT EXISTS threads_title ON threads(
    json_extract(body,'$.title') DESC, json_extract(body,'$.activity_seq') DESC, seq DESC
) WHERE json_extract(body,'$.title') IS NOT NULL;
