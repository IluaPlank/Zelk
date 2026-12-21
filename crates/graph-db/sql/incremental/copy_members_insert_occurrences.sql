WITH inserted AS (
                INSERT INTO symbol_occurrences (
                    workspace_uid, graph_version_id, compilation_unit_id, file_id,
                    src_symbol_id, copied_from_occurrence_id,
                    raw_target_name, expected_edge_kind,
                    line_number, column_number, context_snippet, external_ref, resolution_status
                )
                SELECT o1.workspace_uid, $2, cu_map.new_cu_id, vf2.id,
                       map_src.new_symbol_id, o1.id,
                       o1.raw_target_name, o1.expected_edge_kind,
                       o1.line_number, o1.column_number, o1.context_snippet, o1.external_ref, o1.resolution_status
                FROM symbol_occurrences o1
                JOIN tmp_cu_map cu_map ON cu_map.old_cu_id = o1.compilation_unit_id
                JOIN tmp_symbol_id_map map_src ON map_src.old_symbol_id = o1.src_symbol_id
                JOIN version_files vf1 ON vf1.id = o1.file_id
                JOIN version_files vf2
                  ON vf2.graph_version_id = $2
                 AND vf2.relative_path = vf1.relative_path
                 AND vf2.blob_id = vf1.blob_id
                WHERE o1.graph_version_id = $1
                RETURNING id, copied_from_occurrence_id
            )
            INSERT INTO tmp_occurrence_id_map (old_occurrence_id, new_occurrence_id)
            SELECT copied_from_occurrence_id, id FROM inserted