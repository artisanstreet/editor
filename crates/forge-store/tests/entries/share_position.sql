UPDATE items SET position=(SELECT position FROM items WHERE id=?2),
    body=json_set(body, '$.position', (SELECT position FROM items WHERE id=?2)) WHERE id=?1
