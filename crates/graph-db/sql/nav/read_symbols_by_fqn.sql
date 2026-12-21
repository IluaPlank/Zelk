SELECT symbol_id, name, fqn, kind, subkind, cu_key, COALESCE(implementation_path, definition_path, ''),
                          start_line, end_line, signature, is_exported
                   FROM v_current_symbols WHERE fqn = $1 ORDER BY symbol_id LIMIT 21