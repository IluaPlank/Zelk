SELECT cu.cu_key, s.symbol_key, s.id
             FROM symbols s
             JOIN compilation_units cu ON cu.id = s.compilation_unit_id
             WHERE s.graph_version_id = $1 AND s.identity_source = 'copied'