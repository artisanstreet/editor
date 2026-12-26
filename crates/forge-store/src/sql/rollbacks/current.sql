)
SELECT checkpoint.seq,notice.found,notice.restored,notice.set_aside,notice.at
FROM checkpoint LEFT JOIN notice ON 1
