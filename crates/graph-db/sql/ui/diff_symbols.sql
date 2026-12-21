SELECT change_type, kind || '/' || subkind, old_fqn, new_fqn,
                    coalesce(file_path_v2, file_path_v1), start_line_v2
             FROM audit_symbol_changes($1, $2)
             WHERE NOT $3 OR kind = 'callable'
             LIMIT $4
