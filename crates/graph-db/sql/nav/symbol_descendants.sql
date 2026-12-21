
             SELECT symbol_id, name, fqn, kind, subkind, cu_key, file_path,
                    start_line, end_line, signature, is_exported
             FROM mcp_symbol_descendants($1::bigint[])