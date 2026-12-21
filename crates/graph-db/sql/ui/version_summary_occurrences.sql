SELECT resolution_status, count(*) FROM symbol_occurrences WHERE graph_version_id = $1 GROUP BY 1 ORDER BY 2 DESC
