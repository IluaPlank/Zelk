COPY symbol_occurrences (id, workspace_uid, graph_version_id, compilation_unit_id, file_id, src_symbol_id,
                                  raw_target_name, expected_edge_kind, line_number, column_number, context_snippet,
                                  external_ref, resolution_status) FROM STDIN BINARY