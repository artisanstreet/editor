ValueRow | WITH samples AS (
    SELECT id, thread_id, json_extract(body, '$.started_at') AS started_at,
           json_extract(body, '$.started_at') / 900000 * 900000 AS bucket,
           json_extract(body, '$.engine') AS engine,
           usage_account AS account,
           json_extract(body, '$.seat.account') AS pooled,
           json_extract(body, '$.model') AS model,
           coalesce(json_extract(body, '$.usage.input'), 0) AS input,
           coalesce(json_extract(body, '$.usage.cache_read'), 0) AS cached,
           coalesce(json_extract(body, '$.usage.cache_write'), 0) AS written,
           coalesce(json_extract(body, '$.usage.output'), 0) AS output,
           coalesce(json_extract(body, '$.usage.reasoning'), 0) AS reasoning,
           json_extract(body, '$.usage.cost_usd') AS cost
    FROM runs
    WHERE json_extract(body, '$.started_at') BETWEEN 0 AND cast(?1 as integer)
), ranked AS (
    SELECT bucket, engine, account, pooled, model, input, cached, written, output, reasoning, cost,
           thread_id, row_number() OVER (PARTITION BY thread_id ORDER BY started_at, id) AS ordinal
    FROM samples
    WHERE input + cached + written + output + reasoning > 0
)
SELECT json_object(
    'at', bucket, 'engine', engine, 'account', account, 'pooled', pooled,
    'threads_started', count(threads.id),
    'model', model, 'runs', count(*), 'input', sum(input), 'cached', sum(cached),
    'written', sum(written), 'output', sum(output), 'reasoning', sum(reasoning),
    'priced', count(cost), 'cost_usd', sum(cost)
) AS value
FROM ranked
LEFT JOIN threads ON threads.id = CASE WHEN ordinal = 1 THEN ranked.thread_id END
    AND json_extract(threads.body, '$.parent_thread_id') IS NULL
GROUP BY bucket, engine, account, pooled, model
