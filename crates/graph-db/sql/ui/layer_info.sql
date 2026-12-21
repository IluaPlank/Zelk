SELECT gv.layer_kind, bw.display_name, base.version_number,
                    (SELECT count(*) FROM version_file_groups g WHERE g.graph_version_id = gv.id),
                    (SELECT count(*) FROM version_file_groups g
                      WHERE g.graph_version_id = gv.overlay_base_version_id AND NOT g.is_tombstone)
             FROM graph_versions gv
             LEFT JOIN graph_versions base ON base.id = gv.overlay_base_version_id
             LEFT JOIN workspaces bw ON bw.workspace_uid = gv.overlay_base_workspace_uid
             WHERE gv.id = $1
