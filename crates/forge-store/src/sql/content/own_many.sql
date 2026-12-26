INSERT INTO item_content(item_id,content_id)
SELECT ?1,value FROM json_each(?2)
