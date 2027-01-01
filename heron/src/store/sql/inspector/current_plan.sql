InspectorCurrentPlanRow | SELECT cast(json_extract(plan.body,'$.kind.steps') as text) AS steps,
       EXISTS (
           SELECT 1 FROM items AS prompt
           WHERE prompt.thread_id = plan.thread_id
             AND prompt.kind_type = 'user_message'
             AND prompt.position > plan.position
             AND prompt.parent_id IS NULL
             AND NOT (prompt.run_id IS NOT NULL AND COALESCE(json_extract(prompt.body,'$.kind.steer'),0)=1)
             AND json_extract(prompt.body,'$.kind.from_agent') IS NULL
       ) AS is_asked_since
FROM items AS plan
WHERE plan.thread_id = ?1 AND plan.kind_type = 'plan' AND plan.parent_id IS NULL
ORDER BY plan.position DESC LIMIT 1
