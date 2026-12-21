SELECT vf.relative_path, o.line_number, o.column_number, o.raw_target_name, o.expected_edge_kind, o.id
             FROM symbol_occurrences o
             JOIN version_files vf ON vf.id = o.file_id
             WHERE o.graph_version_id = $1 AND o.copied_from_occurrence_id IS NOT NULL