SELECT cu.cu_key, cu.language, cu.adapter_name || ' ' || cu.adapter_version,
                    cu.semantic_provider || ' ' || cu.semantic_provider_version, cu.semantic_status,
                    cu.capabilities, cu.semantic_report, cu.build_profile,
                    (SELECT count(*) FROM compilation_unit_files f WHERE f.compilation_unit_id = cu.id),
                    (SELECT count(*) FROM symbols s WHERE s.compilation_unit_id = cu.id)
             FROM compilation_units cu WHERE cu.graph_version_id = $1 ORDER BY cu.cu_key
