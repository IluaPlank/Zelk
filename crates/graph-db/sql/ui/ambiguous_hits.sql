WITH top AS (
                 SELECT raw_target_name, count(*) AS n, min(id) AS sample
                 FROM symbol_occurrences
                 WHERE graph_version_id = $1 AND resolution_status = 'ambiguous'
                 GROUP BY 1 ORDER BY 2 DESC, 1 LIMIT $2
             )
             SELECT top.raw_target_name, top.n, vf.relative_path, o.line_number, o.context_snippet, ev.evidence
             FROM top
             JOIN symbol_occurrences o ON o.id = top.sample
             JOIN version_files vf ON vf.id = o.file_id
             LEFT JOIN LATERAL (
                 SELECT e.evidence FROM edges e
                 WHERE e.graph_version_id = o.graph_version_id AND e.occurrence_id = o.id
                   AND e.evidence ? 'candidates'
                 LIMIT 1
             ) ev ON true
             ORDER BY top.n DESC, top.raw_target_name
