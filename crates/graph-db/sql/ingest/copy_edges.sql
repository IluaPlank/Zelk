COPY edges (workspace_uid, graph_version_id, compilation_unit_id, occurrence_id, src_symbol_id,
                     dst_workspace_uid, dst_version_id, dst_symbol_id, edge_kind, core_kind, confidence,
                     resolution_rule_id, evidence, file_id, line_number, column_number, context_snippet)
         FROM STDIN BINARY