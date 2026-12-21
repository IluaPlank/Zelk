SELECT workspace_uid, root_path, current_version_id, previous_version_id
             FROM workspaces WHERE slug = $1 OR display_name = $1