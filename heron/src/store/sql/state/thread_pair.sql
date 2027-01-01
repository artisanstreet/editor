StateThreadPairRow | SELECT caller.body, target.body AS other
FROM threads caller
LEFT JOIN threads target ON target.id = ?2
WHERE caller.id = ?1
