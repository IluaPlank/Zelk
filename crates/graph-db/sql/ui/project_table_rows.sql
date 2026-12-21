SELECT w.workspace_uid::text,
       (SELECT count(*) FROM symbols s WHERE s.graph_version_id = w.current_version_id),
       (SELECT count(*) FROM symbol_declarations d WHERE d.graph_version_id = w.current_version_id),
       (SELECT count(*) FROM symbol_occurrences o WHERE o.graph_version_id = w.current_version_id),
       (SELECT count(*) FROM edges e WHERE e.graph_version_id = w.current_version_id),
       (SELECT count(*) FROM version_files f WHERE f.graph_version_id = w.current_version_id),
       (SELECT count(*) FROM version_file_groups g WHERE g.graph_version_id = w.current_version_id),
       (SELECT count(*) FROM compilation_units u WHERE u.graph_version_id = w.current_version_id)
FROM workspaces w
WHERE w.current_version_id IS NOT NULL
