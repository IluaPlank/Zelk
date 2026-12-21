SELECT gv.id, gv.status,
                    gv.id IN (coalesce(w.current_version_id, 0), coalesce(w.previous_version_id, 0), coalesce($2::bigint, 0))
                    OR gv.is_pinned
                    OR EXISTS (SELECT 1 FROM graph_versions o WHERE o.overlay_base_version_id = gv.id) AS protected,
                    EXISTS (SELECT 1 FROM version_files f WHERE f.graph_version_id = gv.id) AS has_rows
             FROM graph_versions gv
             JOIN workspaces w ON w.workspace_uid = gv.workspace_uid
             WHERE gv.workspace_uid = $1
             ORDER BY gv.version_number DESC