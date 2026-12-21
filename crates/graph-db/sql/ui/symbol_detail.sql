SELECT s.id, s.fqn, s.kind, s.subkind, cu.cu_key, vf.relative_path, s.start_line, s.signature, s.is_exported,
                    s.doc_comment, s.attributes, s.logical_symbol_id, s.symbol_key
             FROM symbols s
             JOIN compilation_units cu ON cu.id = s.compilation_unit_id
             JOIN version_files vf ON vf.id = s.definition_file_id
             WHERE s.graph_version_id = $1 AND s.id = $2
