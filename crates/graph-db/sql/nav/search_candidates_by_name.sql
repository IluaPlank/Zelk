SELECT symbol_id AS id FROM v_current_symbols WHERE name ~* $1
         UNION
         SELECT symbol_id FROM v_current_symbols WHERE fqn ~* $1