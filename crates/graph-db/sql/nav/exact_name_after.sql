SELECT {{columns}}
FROM v_current_symbols s
WHERE s.name = $1
  AND ($2::text IS NULL OR s.kind = $2)
  AND ($3::text IS NULL OR s.subkind = $3)
  AND s.symbol_id > $4
ORDER BY s.symbol_id
LIMIT {{limit}}