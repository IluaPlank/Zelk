COPY symbols (id, workspace_uid, graph_version_id, compilation_unit_id, definition_file_id, implementation_file_id,
                       parent_symbol_id, symbol_key, logical_symbol_id, identity_source, name, fqn, kind, subkind,
                       start_line, end_line, start_col, end_col, signature, doc_comment, is_exported, body_hash,
                       fingerprint, hash_scheme, attributes, search_tokens) FROM STDIN BINARY