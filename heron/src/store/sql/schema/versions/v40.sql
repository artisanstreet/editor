ALTER TABLE runs ADD COLUMN usage_account TEXT;
CREATE INDEX runs_started_at ON runs(json_extract(body, '$.started_at'));
