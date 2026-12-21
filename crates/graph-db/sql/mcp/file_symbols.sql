SELECT symbol_id, name, fqn, kind, subkind, cu_key, file_path,
       start_line, end_line, signature, is_exported
FROM mcp_symbols_in_file($1)
WHERE ($2::int IS NULL OR (start_line, symbol_id) > ($2, $3))
  AND ($5::text IS NULL OR strpos(lower(name), lower($5)) > 0 OR strpos(lower(fqn), lower($5)) > 0)
  AND ($6::text IS NULL OR kind = $6)
ORDER BY start_line, symbol_id
LIMIT $4
