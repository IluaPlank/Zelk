SELECT symbol_id, fqn, COALESCE(implementation_path, definition_path, '') FROM v_current_symbols WHERE symbol_id = ANY($1)
