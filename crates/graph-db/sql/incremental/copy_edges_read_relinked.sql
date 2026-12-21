SELECT o.id, vf.relative_path, o.line_number, o.column_number, o.raw_target_name, o.expected_edge_kind
             FROM tmp_relink r
             JOIN symbol_occurrences o ON o.id = r.id
             JOIN version_files vf ON vf.id = o.file_id