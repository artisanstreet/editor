SELECT EXISTS (
    SELECT 1 FROM (SELECT paths FROM item_text ORDER BY rowid DESC LIMIT ?2)
    WHERE instr(paths,?1)>0 LIMIT 1 OFFSET 1
)
