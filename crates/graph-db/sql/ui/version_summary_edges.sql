SELECT edge_kind, count(*) FROM edges WHERE graph_version_id = $1 GROUP BY 1 ORDER BY 2 DESC
