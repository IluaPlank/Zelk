SELECT coalesce(pa.parse_status, 'не разбирается'), count(*)
             FROM compilation_unit_files cuf LEFT JOIN parse_artifacts pa ON pa.id = cuf.parse_artifact_id
             WHERE cuf.graph_version_id = $1 GROUP BY 1 ORDER BY 2 DESC
