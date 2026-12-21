SELECT symbol_id, fqn, name, start_line, end_line
FROM mcp_symbols_in_file($1)
WHERE start_line <= $2 AND end_line >= $2
ORDER BY (end_line - start_line), symbol_id
LIMIT 1
