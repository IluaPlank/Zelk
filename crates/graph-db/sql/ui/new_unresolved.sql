SELECT hallucinated_or_broken_call, inside_symbol_fqn, file_path, line_number, context_snippet
             FROM audit_new_unresolved($1, $2)
             WHERE notice IS NULL
             LIMIT $3
