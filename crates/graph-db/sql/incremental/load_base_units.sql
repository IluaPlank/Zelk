SELECT cu_key, build_profile_hash, adapter_name, adapter_version,
                    semantic_provider, semantic_provider_version, semantic_tool, semantic_status
             FROM compilation_units WHERE graph_version_id = $1