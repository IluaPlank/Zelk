SELECT vf.relative_path, pa.parse_status, pa.parse_error_msg
             FROM compilation_unit_files cuf
             JOIN parse_artifacts pa ON pa.id = cuf.parse_artifact_id
             JOIN version_files vf ON vf.id = cuf.file_id
             WHERE cuf.graph_version_id = $1 AND pa.parse_status <> 'ok'
             ORDER BY vf.relative_path LIMIT $2
