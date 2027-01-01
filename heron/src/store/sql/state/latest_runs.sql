BodyRow | SELECT r.body FROM json_each(?1) page
CROSS JOIN runs r ON r.rowid=(
    SELECT rowid FROM runs WHERE thread_id=page.value ORDER BY rowid DESC LIMIT 1
)
WHERE ?2 OR r.status!='done'
