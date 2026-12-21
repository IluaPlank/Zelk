SELECT count(*) FROM (
                 SELECT raw_target_name FROM symbol_occurrences
                 WHERE graph_version_id = $1 AND resolution_status = $2
                 GROUP BY raw_target_name
             ) n
