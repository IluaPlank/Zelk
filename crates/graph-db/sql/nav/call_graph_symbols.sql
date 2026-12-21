SELECT symbol_id, fqn, COALESCE(implementation_path, definition_path, ''), start_line, end_line, cu_key
                 FROM v_current_symbols WHERE symbol_id = ANY($1)