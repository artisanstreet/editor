UPDATE runs SET body = json_set(body, '$.id', ?2) WHERE id = ?1;
