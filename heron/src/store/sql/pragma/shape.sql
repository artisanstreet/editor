ShapeOfFileRow | SELECT v.user_version AS version, p.page_count AS pages, f.freelist_count AS free
FROM pragma_user_version v, pragma_page_count p, pragma_freelist_count f
