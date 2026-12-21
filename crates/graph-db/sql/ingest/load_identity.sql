SELECT cu.cu_key, s.symbol_key, s.logical_symbol_id, s.kind, s.subkind, s.name, s.fingerprint,
                    vf.relative_path
             FROM symbols s
             JOIN compilation_units cu ON cu.id = s.compilation_unit_id
             JOIN version_files vf ON vf.id = s.definition_file_id
             WHERE s.graph_version_id = $1