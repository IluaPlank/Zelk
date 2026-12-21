INSERT INTO graph_versions (workspace_uid, version_number, base_version_id, source_revision_id,
                                         indexing_mode_used, ontology_version, adapters_json, layer_kind,
                                         overlay_base_workspace_uid, overlay_base_version_id)
             SELECT $1, coalesce(max(version_number), 0) + 1, $2, $3, $8, $4, $5,
                    CASE WHEN $7::bigint IS NULL THEN 'full' ELSE 'overlay' END, $6, $7
             FROM graph_versions WHERE workspace_uid = $1
             RETURNING id, version_number