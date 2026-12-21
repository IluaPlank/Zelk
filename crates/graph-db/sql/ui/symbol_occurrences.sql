SELECT o.raw_target_name, o.resolution_status, o.expected_edge_kind, o.line_number, o.context_snippet, vf.relative_path
             FROM symbol_occurrences o
             JOIN version_files vf ON vf.id = o.file_id
             WHERE o.graph_version_id = $1 AND o.src_symbol_id = $2 AND o.resolution_status <> 'resolved'
             ORDER BY o.line_number LIMIT 200
