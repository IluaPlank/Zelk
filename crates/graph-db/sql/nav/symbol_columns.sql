
    s.symbol_id, s.name, s.fqn, s.kind, s.subkind, s.cu_key,
    COALESCE(s.implementation_path, s.definition_path),
    s.start_line, s.end_line, s.signature, s.is_exported