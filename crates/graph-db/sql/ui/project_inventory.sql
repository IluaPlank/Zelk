SELECT w.display_name,
       w.slug,
       w.root_path,
       w.workspace_kind,
       w.workspace_uid::text,
       COALESCE(b.display_name, ''),
       COALESCE(gv.version_number, 0),
       COALESCE(gv.layer_kind, ''),
       COALESCE(gv.status, ''),
       COALESCE(gv.symbols_count, 0),
       COALESCE(gv.edges_count, 0),
       COALESCE(gv.files_count, 0),
       w.current_version_id IS NOT NULL
FROM workspaces w
LEFT JOIN graph_versions gv ON gv.id = w.current_version_id
LEFT JOIN workspaces b ON b.workspace_uid = w.baseline_workspace_uid
ORDER BY CASE w.workspace_kind WHEN 'baseline' THEN 0 WHEN 'standalone' THEN 1 ELSE 2 END,
         w.display_name
