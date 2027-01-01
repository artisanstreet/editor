PlacedCountRow | SELECT (SELECT COUNT(*) FROM items) AS items, (SELECT COUNT(*) FROM entries) AS placed
