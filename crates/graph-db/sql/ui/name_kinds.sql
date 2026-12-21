SELECT expected_edge_kind, count(*)::bigint, coalesce(sum(n), 0)::bigint
             FROM (
                 SELECT raw_target_name, expected_edge_kind, count(*) AS n
                 FROM symbol_occurrences
                 WHERE graph_version_id = $1 AND resolution_status = $2
                   AND raw_target_name ILIKE $3 ESCAPE '\'
                 GROUP BY raw_target_name, expected_edge_kind
             ) t
             GROUP BY expected_edge_kind
             ORDER BY 2 DESC, 1
