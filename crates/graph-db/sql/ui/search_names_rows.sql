WITH top AS (
                 SELECT raw_target_name, expected_edge_kind, count(*) AS n, min(id) AS sample
                 FROM symbol_occurrences
                 WHERE graph_version_id = $1 AND resolution_status = $2
                   AND raw_target_name ILIKE $3 ESCAPE '\'
                   AND ($4 = '' OR expected_edge_kind = $4)
                 GROUP BY 1, 2 ORDER BY 3 DESC, 1 LIMIT $5 OFFSET $6
             )
             SELECT top.raw_target_name, top.expected_edge_kind, top.n, vf.relative_path, o.line_number,
                    o.context_snippet, s.fqn
             FROM top
             JOIN symbol_occurrences o ON o.id = top.sample
             JOIN version_files vf ON vf.id = o.file_id
             JOIN symbols s ON s.id = o.src_symbol_id
             ORDER BY top.n DESC, top.raw_target_name
