SELECT caller.body, target.body
FROM threads caller
LEFT JOIN threads target ON target.id = ?2
WHERE caller.id = ?1
