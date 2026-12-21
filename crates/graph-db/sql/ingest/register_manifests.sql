INSERT INTO adapter_manifests (adapter_name, adapter_version, component_kind, grammar_version,
                                                hash_scheme, ontology_version, capabilities)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)
                 ON CONFLICT (adapter_name, adapter_version) DO NOTHING