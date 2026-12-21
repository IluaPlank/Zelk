WITH inserted AS (
                INSERT INTO symbols (
                    workspace_uid, graph_version_id, compilation_unit_id,
                    definition_file_id, implementation_file_id, copied_from_symbol_id,
                    symbol_key, logical_symbol_id, identity_source,
                    name, fqn, kind, subkind,
                    start_line, end_line, start_col, end_col,
                    signature, doc_comment, is_exported, body_hash, fingerprint, hash_scheme,
                    attributes, search_tokens
                )
                SELECT
                    s1.workspace_uid, $2, cu_map.new_cu_id,
                    vf_def2.id, vf_impl2.id, s1.id,
                    s1.symbol_key, s1.logical_symbol_id, 'copied',
                    s1.name, s1.fqn, s1.kind, s1.subkind,
                    s1.start_line, s1.end_line, s1.start_col, s1.end_col,
                    s1.signature, s1.doc_comment, s1.is_exported, s1.body_hash, s1.fingerprint, s1.hash_scheme,
                    s1.attributes, s1.search_tokens
                FROM symbols s1
                JOIN tmp_cu_map cu_map ON cu_map.old_cu_id = s1.compilation_unit_id
                JOIN version_files vf_def1 ON vf_def1.id = s1.definition_file_id
                JOIN version_files vf_def2
                  ON vf_def2.graph_version_id = $2
                 AND vf_def2.relative_path = vf_def1.relative_path
                 AND vf_def2.blob_id = vf_def1.blob_id
                LEFT JOIN version_files vf_impl1 ON vf_impl1.id = s1.implementation_file_id
                LEFT JOIN version_files vf_impl2
                  ON vf_impl2.graph_version_id = $2
                 AND vf_impl2.relative_path = vf_impl1.relative_path
                WHERE s1.graph_version_id = $1
                RETURNING id, copied_from_symbol_id
            )
            INSERT INTO tmp_symbol_id_map (old_symbol_id, new_symbol_id)
            SELECT copied_from_symbol_id, id FROM inserted