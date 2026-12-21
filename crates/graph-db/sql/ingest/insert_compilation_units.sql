INSERT INTO compilation_units (workspace_uid, graph_version_id, cu_key, language, build_profile,
                    build_profile_hash, adapter_name, adapter_version, semantic_provider, semantic_provider_version,
                    semantic_tool, semantic_status, capabilities, semantic_report)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) RETURNING id