UPDATE workspaces SET display_name = $2, primary_stack = $3, source_layout = $4, config_json = $5, updated_at = now()
             WHERE workspace_uid = $1