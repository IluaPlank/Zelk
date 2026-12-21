SELECT inside_symbol_fqn, notice, context_snippet FROM audit_new_unresolved($1, $2) WHERE notice IS NOT NULL
             UNION
             SELECT caller_fqn_to_fix, notice, call_snippet_in_code FROM audit_stale_callers($1, $2) WHERE notice IS NOT NULL
