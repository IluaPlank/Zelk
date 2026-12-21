SELECT symbol_id AS id FROM v_current_symbols WHERE search_tokens ~* $1
         UNION
         SELECT symbol_id FROM v_current_symbols WHERE fqn ~* $1
         UNION
         SELECT symbol_id FROM v_current_symbols WHERE search_tsv @@ websearch_to_tsquery('russian', $2)