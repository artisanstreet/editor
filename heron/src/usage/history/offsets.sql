Offset | SELECT path, offset FROM scanned WHERE path IN (SELECT value FROM json_each(?1))
