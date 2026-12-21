INSERT INTO workspaces (slug, display_name, root_path, primary_stack, source_layout, indexing_mode)
VALUES ($1, $2, $3, $4, $5, 'full') RETURNING {{columns}}