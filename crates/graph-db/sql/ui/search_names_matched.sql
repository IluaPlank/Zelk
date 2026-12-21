SELECT count(*) FROM (
                     SELECT raw_target_name, expected_edge_kind FROM symbol_occurrences
                     WHERE graph_version_id = $1 AND resolution_status = $2
                       AND raw_target_name ILIKE $3 ESCAPE '\'
                       AND ($4 = '' OR expected_edge_kind = $4)
                     GROUP BY 1, 2
                 ) n
