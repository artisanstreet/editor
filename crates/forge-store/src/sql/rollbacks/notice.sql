WITH notice AS (
    SELECT found,restored,set_aside,at FROM database_rollbacks WHERE id=1
), checkpoint(seq) AS (
