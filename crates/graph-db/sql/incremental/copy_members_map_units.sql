INSERT INTO tmp_cu_map (old_cu_id, new_cu_id)
         SELECT cu1.id, cu2.id
         FROM compilation_units cu1
         JOIN compilation_units cu2
           ON cu2.graph_version_id = $2 AND cu2.cu_key = cu1.cu_key
          AND cu2.build_profile_hash = cu1.build_profile_hash
          AND cu2.adapter_name = cu1.adapter_name
          AND cu2.adapter_version = cu1.adapter_version
          AND cu2.semantic_provider = cu1.semantic_provider
          AND cu2.semantic_provider_version = cu1.semantic_provider_version
          AND cu2.semantic_tool IS NOT DISTINCT FROM cu1.semantic_tool
         WHERE cu1.graph_version_id = $1