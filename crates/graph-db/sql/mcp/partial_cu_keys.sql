SELECT DISTINCT s.cu_key FROM v_current_symbols s
             JOIN v_current_compilation_units cu ON cu.cu_key = s.cu_key
             WHERE s.symbol_id = ANY($1) AND cu.semantic_status <> 'complete'
             ORDER BY 1
