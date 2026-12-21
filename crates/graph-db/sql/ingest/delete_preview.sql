WITH RECURSIVE walk AS (
                 SELECT gv.id, ARRAY[gv.id] AS path
                 FROM graph_versions gv
                 WHERE gv.id = $1 AND gv.workspace_uid = $2
                 UNION
                 SELECT child.id, walk.path || child.id
                 FROM graph_versions child
                 JOIN walk ON child.overlay_base_version_id = walk.id
                 WHERE NOT child.id = ANY(walk.path) AND cardinality(walk.path) < 30
             ),
             dep AS (SELECT DISTINCT id FROM walk)
             SELECT gv.id, gv.version_number, gv.status, gv.is_pinned, gv.overlay_base_version_id,
                    gv.workspace_uid = $2,
                    coalesce(w.current_version_id = gv.id, false),
                    w.display_name
             FROM dep
             JOIN graph_versions gv ON gv.id = dep.id
             JOIN workspaces w ON w.workspace_uid = gv.workspace_uid
             ORDER BY gv.version_number