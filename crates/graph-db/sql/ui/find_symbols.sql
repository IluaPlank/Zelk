SELECT s.id, s.fqn, s.kind, s.subkind, coalesce(cu.cu_key, ''), coalesce(vf.relative_path, ''),
                    coalesce(s.start_line, 0), s.signature, s.is_exported
             FROM symbols s
             LEFT JOIN compilation_units cu ON cu.id = s.compilation_unit_id
             LEFT JOIN version_files vf ON vf.id = s.definition_file_id
             WHERE s.graph_version_id = $1 AND (s.name ILIKE $2 ESCAPE '\' OR s.fqn ILIKE $2 ESCAPE '\')
             ORDER BY s.name, s.fqn
             LIMIT $3
