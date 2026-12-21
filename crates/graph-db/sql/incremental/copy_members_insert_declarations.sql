INSERT INTO symbol_declarations (
                workspace_uid, graph_version_id, symbol_id, file_id, declaration_role,
                start_line, end_line, start_col, end_col, body_hash, copied_from_declaration_id
            )
            SELECT d1.workspace_uid, $2, map.new_symbol_id, vf2.id, d1.declaration_role,
                   d1.start_line, d1.end_line, d1.start_col, d1.end_col, d1.body_hash, d1.id
            FROM symbol_declarations d1
            JOIN tmp_symbol_id_map map ON map.old_symbol_id = d1.symbol_id
            JOIN version_files vf1 ON vf1.id = d1.file_id
            JOIN version_files vf2
              ON vf2.graph_version_id = $2
             AND vf2.relative_path = vf1.relative_path
             AND vf2.blob_id = vf1.blob_id
            WHERE d1.graph_version_id = $1