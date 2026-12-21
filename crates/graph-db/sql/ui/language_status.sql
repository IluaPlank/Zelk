SELECT language, semantic_status,
                    NULLIF(max(semantic_report->>'user_action'), ''),
                    NULLIF(max(semantic_report->>'reason'), '')
             FROM compilation_units
             WHERE graph_version_id = $1
             GROUP BY language, semantic_status
             ORDER BY language, semantic_status
