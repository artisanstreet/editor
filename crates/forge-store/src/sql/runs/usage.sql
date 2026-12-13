WITH samples AS (
    SELECT json_extract(body, '$.started_at') / 900000 * 900000 AS bucket,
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
    WHERE json_extract(body, '$.started_at') BETWEEN ?1 AND ?2
)
SELECT json_object(
    'at', bucket, 'engine', engine, 'account', account, 'pooled', pooled,
    'model', model, 'runs', count(*), 'input', sum(input), 'cached', sum(cached),
    'written', sum(written), 'output', sum(output), 'reasoning', sum(reasoning),
    'priced', count(cost), 'cost_usd', sum(cost)
)
FROM samples
WHERE input + cached + written + output + reasoning > 0
GROUP BY bucket, engine, account, pooled, model
