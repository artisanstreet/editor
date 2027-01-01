StateMaxSeqRow | SELECT MAX(
    COALESCE((SELECT MAX(seq) FROM projects), 0),
    COALESCE((SELECT MAX(seq) FROM threads), 0),
    COALESCE((SELECT MAX(seq) FROM items), 0),
    COALESCE((SELECT MAX(seq) FROM runs), 0),
    COALESCE((SELECT MAX(seq) FROM removed_threads), 0),
    COALESCE((SELECT MAX(seq) FROM kv), 0)) AS seq
