INSERT INTO edges (
                workspace_uid, graph_version_id, compilation_unit_id, occurrence_id,
                src_symbol_id, dst_workspace_uid, dst_version_id, dst_symbol_id,
                edge_kind, core_kind, confidence, resolution_rule_id, evidence,
                file_id, line_number, column_number, context_snippet
            )
            SELECT e1.workspace_uid, $2, cu_map.new_cu_id, map_occ.new_occurrence_id,
                   map_src.new_symbol_id, e1.workspace_uid, $2, map_dst.new_symbol_id,
                   e1.edge_kind, e1.core_kind, e1.confidence, e1.resolution_rule_id, e1.evidence,
                   vf2.id, e1.line_number, e1.column_number, e1.context_snippet
            FROM edges e1
            JOIN tmp_cu_map cu_map ON cu_map.old_cu_id = e1.compilation_unit_id
            JOIN tmp_symbol_id_map map_src ON map_src.old_symbol_id = e1.src_symbol_id
            JOIN tmp_symbol_id_map map_dst ON map_dst.old_symbol_id = e1.dst_symbol_id
            LEFT JOIN tmp_occurrence_id_map map_occ ON map_occ.old_occurrence_id = e1.occurrence_id
            JOIN version_files vf1 ON vf1.id = e1.file_id
            JOIN version_files vf2
              ON vf2.graph_version_id = $2 AND vf2.relative_path = vf1.relative_path
            WHERE e1.graph_version_id = $1
              AND (e1.occurrence_id IS NULL OR map_occ.new_occurrence_id IS NOT NULL)