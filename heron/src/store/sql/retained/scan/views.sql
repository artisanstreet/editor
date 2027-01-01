CREATE TEMP VIEW scanned_tables AS
SELECT m.name AS name, l.wr AS wr
FROM sqlite_schema m, pragma_table_info(m.name) c, pragma_table_list(m.name) l
WHERE m.type = 'table' AND c.name = 'body' AND l.schema = 'main';
