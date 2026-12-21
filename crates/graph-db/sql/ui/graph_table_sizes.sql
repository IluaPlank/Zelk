SELECT c.relname, pg_total_relation_size(c.oid)::bigint
FROM pg_class c
JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE n.nspname = 'public'
  AND c.relkind = 'r'
  AND c.relname = ANY($1::text[])
ORDER BY pg_total_relation_size(c.oid) DESC, c.relname
