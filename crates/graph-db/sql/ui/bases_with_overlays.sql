SELECT DISTINCT base.id
             FROM graph_versions base
             JOIN graph_versions child ON child.overlay_base_version_id = base.id
             WHERE base.workspace_uid = $1
